//! Reading messages: message views, wire headers and channel history for a caller.

use std::collections::BTreeMap;

use org_proto::chat::{
    ChatMessageView, ChatMessagesParams, ChatMessagesResult, ConversationKind,
    HandoffAcceptanceView, ReactionView,
};
use org_proto::msg::{
    is_urgent, json_string_len, MessageLifecycleState, Meta, DEFAULT_PAGE_LIMIT, KIND_MSG,
    KIND_REPLY, MAX_PAGE_LIMIT,
};
use org_proto::{ApiError, ErrorCode};
use org_store::Id;

use crate::messaging::{
    access::may_read,
    auto_channels::{conversation_catalog_including_auto, virtual_auto_channels},
    ports::{ChatMessageDetails, ConversationMessageFilter, MessagingRead, ThreadActivity},
    records::{ConversationRecord, MessageRecord, RecipientStateRecord},
};

use super::catchup::{checked_anchor, marker_anchor, snippet, ChannelCatchup};
use super::conversations::find_channel;

/// Resolves a conversation UUIDv7, `#channel` or channel name the caller may read.
pub(super) fn resolve_conversation_ref(
    read: &impl MessagingRead,
    owner: &Id,
    caller: &Id,
    reference: &str,
    now_utc: &str,
) -> Result<ConversationRecord, ApiError> {
    let trimmed = reference.trim();
    let parsed_id = Id::parse(trimmed).ok();
    if let Some(id) = &parsed_id {
        let persisted = read
            .conversation(id)
            .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to load conversations"))?;
        if let Some(conv) = persisted {
            return require_read_access(read, owner, caller, conv);
        }
    }
    let catalog = conversation_catalog_including_auto(read, now_utc, false)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to load conversations"))?;
    let by_id = parsed_id.and_then(|cid| catalog.iter().find(|c| c.id == cid).cloned());
    let conv = by_id
        .or_else(|| find_channel(&catalog, trimmed))
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "conversation not found"))?;
    let mut conv = require_read_access(read, owner, caller, conv)?;
    read.load_conversation_children(std::slice::from_mut(&mut conv))
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to load conversations"))?;
    Ok(conv)
}

fn require_read_access(
    read: &impl MessagingRead,
    owner: &Id,
    caller: &Id,
    conv: ConversationRecord,
) -> Result<ConversationRecord, ApiError> {
    let allowed = may_read(read, owner, caller, &conv)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to resolve members"))?;
    if !allowed {
        return Err(ApiError::new(ErrorCode::NotFound, "conversation not found"));
    }
    Ok(conv)
}

fn resolve_messages_target(
    read: &impl MessagingRead,
    owner: &Id,
    caller: &Id,
    params: &ChatMessagesParams,
    now_utc: &str,
) -> Result<ConversationRecord, ApiError> {
    if let Some(ref_str) = &params.conversation {
        return resolve_conversation_ref(read, owner, caller, ref_str, now_utc);
    }
    let Some(tid) = &params.thread_id else {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "pass --conversation or --thread",
        ));
    };
    let conversation_id = read
        .message_conversation(tid)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read thread"))?
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "thread not found"))?;
    let failed = |_| ApiError::new(ErrorCode::StorageError, "failed to load conversations");
    let conv = match read.conversation(&conversation_id).map_err(failed)? {
        Some(conv) => conv,
        None => virtual_auto_channels(read, now_utc)
            .map_err(failed)?
            .into_iter()
            .find(|conv| conv.id == conversation_id)
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "conversation not found"))?,
    };
    require_read_access(read, owner, caller, conv)
}

/// Refuses flag combinations a catch-up read cannot honor (`TASK-99` rung 2).
fn check_read_shape(params: &ChatMessagesParams) -> Result<(), ApiError> {
    let invalid = |msg: &str| Err(ApiError::new(ErrorCode::InvalidRequest, msg));
    if params.since_read && params.conversation.is_none() {
        return invalid("since_read needs a conversation or channel");
    }
    for (field, anchor) in [
        ("after_id", &params.after_id),
        ("page_after_id", &params.page_after_id),
    ] {
        if anchor
            .as_deref()
            .is_some_and(|id| !org_proto::is_uuid_v7(id))
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                format!("{field} must be a canonical lowercase UUIDv7 message ID"),
            ));
        }
    }
    if params.page_after_id.is_some() && !params.is_delta() {
        return invalid("page_after_id pages a delta read: pass since_read or after_id with it");
    }
    if params.is_delta() && params.cursor.is_some() {
        return invalid(
            "a delta read pages forward with page_after_id = next_after_id, not cursor",
        );
    }
    if params.top_level_only && params.thread_id.is_some() {
        return invalid("top_level_only lists thread roots; a thread read lists its replies");
    }
    Ok(())
}

/// How one message is shown: full, or headers-only with a snippet.
#[derive(Clone, Copy)]
struct ViewShape<'a> {
    headers_only: bool,
    threads: &'a BTreeMap<String, ThreadActivity>,
}

fn build_chat_message_view(
    m: MessageRecord,
    thread_id: String,
    local_seq: u64,
    shape: ViewShape<'_>,
    details: ChatMessageDetails,
) -> ChatMessageView {
    let reactions = details
        .reactions
        .into_iter()
        .map(|r| ReactionView {
            employee_id: r.employee_id.as_str().to_owned(),
            reaction: r.reaction,
            created_at: r.created_at,
        })
        .collect();
    let answer_file = details.answer;
    let acceptance = answer_file.as_ref().and_then(|a| {
        Some(HandoffAcceptanceView {
            accepted_by: a.accepted_by.as_ref()?.as_str().to_owned(),
            accepted_at: a.accepted_at.clone()?,
            reason: a.reason.clone(),
        })
    });
    let (answer, withdrawal) = answer_file
        .as_ref()
        .map(crate::messaging::ask_card::decode_ask_answer_file)
        .unwrap_or((None, None));
    let mentions = m
        .metadata
        .get("mentions")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let (reply_count, latest_reply_at) = shape.threads.get(&m.id).map_or((0, None), |thread| {
        (thread.reply_count, Some(thread.latest_reply_at.clone()))
    });
    let (body, snippet_text, body_bytes, meta) = if shape.headers_only {
        let bytes = m.body_markdown.len() as u64;
        (
            None,
            Some(snippet(&m.body_markdown)),
            Some(bytes),
            Meta::new(),
        )
    } else {
        (Some(m.body_markdown), None, None, m.metadata)
    };
    let attachments = crate::messaging::files::metas(
        &m.attachments,
        &m.created_at,
        m.sender_employee_id.as_ref(),
    );
    ChatMessageView {
        attachment_count: m.attachments.len() as u64,
        attachments,
        id: m.id,
        conversation_id: m.conversation_id.as_str().to_owned(),
        thread_id,
        reply_to: m.reply_to_message_id,
        also_in_channel: m.also_in_channel,
        sender_kind: m.sender_kind.as_str().to_owned(),
        sender_employee_id: m.sender_employee_id.map(|i| i.as_str().to_owned()),
        sender_display_name: m.sender_display_name,
        kind: m.kind,
        priority: m.priority,
        subject: m.subject,
        body,
        snippet: snippet_text,
        body_bytes,
        meta,
        created_at: m.created_at,
        origin_sequence: local_seq,
        reply_count,
        latest_reply_at,
        mentions,
        reactions,
        acceptance,
        answer,
        withdrawal,
    }
}

pub fn list_chat_messages(
    read: &impl MessagingRead,
    owner: &Id,
    caller: &Id,
    params: &ChatMessagesParams,
    now_utc: &str,
) -> Result<ChatMessagesResult, ApiError> {
    let limit = params.limit.unwrap_or(DEFAULT_PAGE_LIMIT) as usize;
    if limit == 0 || limit > MAX_PAGE_LIMIT as usize {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "limit must be 1..=100",
        ));
    }
    check_read_shape(params)?;
    let conv = resolve_messages_target(read, owner, caller, params, now_utc)?;
    let delta = params.is_delta();
    let marker = if params.since_read {
        read.read_marker(&conv.id, caller)
            .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read the read marker"))?
    } else {
        None
    };
    let marker_bound = marker_anchor(read, &conv.id, marker.as_ref())?;
    let requested = checked_anchor(read, &conv.id, params.after_id.as_deref(), "after_id")?;
    let page_after = checked_anchor(
        read,
        &conv.id,
        params.page_after_id.as_deref(),
        "page_after_id",
    )?;
    let base = marker_bound.position.max(requested);
    let before = params
        .cursor
        .map(|sequence| read.message_position_at_sequence(&conv.id, sequence))
        .transpose()
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read the message cursor"))?
        .flatten();
    let base_filter = ConversationMessageFilter {
        after_time: marker_bound.time,
        after_position: base.as_ref(),
        before_position: before.as_ref(),
        // Missing and ambiguous legacy anchors retain the numeric cutoff.
        before_sequence: params.cursor.filter(|_| before.is_none()),
        thread_id: params.thread_id.as_deref(),
        skip_sender: params.since_read.then_some(caller),
        top_level_only: params.top_level_only,
        attachments: params.attachment_filter(),
    };
    let filter = ConversationMessageFilter {
        after_position: base.as_ref().max(page_after.as_ref()),
        ..base_filter
    };
    let mut page = read
        .conversation_message_page(&conv.id, filter, !delta, limit + 1)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read messages"))?;
    let more = page.len() > limit;
    if more {
        if delta {
            page.pop();
        } else {
            page.remove(0);
        }
    }
    let total = delta
        .then(|| read.count_conversation_messages(&conv.id, base_filter))
        .transpose()
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to count messages"))?;
    let next_cursor = (!delta && more)
        .then(|| page.first().map(|row| row.local_seq))
        .flatten();
    let next_after_id = (delta && more)
        .then(|| page.last().map(|row| row.message.id.clone()))
        .flatten();
    let roots: Vec<_> = page.iter().map(|row| row.message.id.as_str()).collect();
    let threads = read
        .thread_activity(&conv.id, &roots)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read thread activity"))?;
    let mut details = read
        .chat_message_details(&roots)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read message details"))?;
    let shape = ViewShape {
        headers_only: params.headers_only,
        threads: &threads,
    };
    let messages = page
        .into_iter()
        .map(|row| {
            let msg = row.message;
            let thread_id = msg.thread_root_id.clone().unwrap_or_else(|| msg.id.clone());
            let details = details.remove(&msg.id).unwrap_or_default();
            build_chat_message_view(msg, thread_id, row.local_seq, shape, details)
        })
        .collect();
    Ok(ChatMessagesResult {
        conversation_id: conv.id.as_str().to_owned(),
        messages,
        next_cursor,
        next_after_id,
        total,
    })
}

/// Converts a `MessageRecord` + optional `RecipientStateRecord` into an `org_proto::msg::MessageHeader`.
pub fn to_wire_header(
    msg: &MessageRecord,
    state: Option<&RecipientStateRecord>,
    local_seq: u64,
) -> org_proto::msg::MessageHeader {
    let from_member_id = msg
        .sender_employee_id
        .as_ref()
        .map(|i| i.as_str().to_owned())
        .unwrap_or_else(|| org_proto::msg::OFFICE_SENDER.to_owned());
    let to_member_id = state
        .map(|s| s.employee_id.as_str().to_owned())
        .unwrap_or_else(|| msg.conversation_id.as_str().to_owned());
    let to_display_name = state
        .and_then(|s| s.recipient_display_name.clone())
        .unwrap_or_else(|| to_member_id.clone());
    let meta_bytes = if msg.metadata.is_empty() {
        0
    } else {
        serde_json::to_vec(&msg.metadata)
            .map(|b| b.len() as u64)
            .unwrap_or(0)
    };
    org_proto::msg::MessageHeader {
        id: msg.id.clone(),
        thread_id: msg.thread_root_id.clone().unwrap_or_else(|| msg.id.clone()),
        reply_to: msg.reply_to_message_id.clone(),
        from_member_id,
        from_display_name: msg.sender_display_name.clone(),
        to_member_id,
        to_display_name,
        kind: msg.kind.clone(),
        priority: msg.priority,
        urgent: is_urgent(&msg.kind, msg.priority),
        subject: msg.subject.clone(),
        created_at: msg.created_at.clone(),
        expires_at: msg.expires_at.clone(),
        ttl_ms: msg.ttl_ms,
        body_bytes: json_string_len(&msg.body_markdown) as u64,
        meta_bytes,
        local_seq,
        state: state.map_or(MessageLifecycleState::Unread, |s| s.state),
        triage_gen: state.map_or(0, |s| s.triage_generation),
        snoozed_until: state.and_then(|s| s.snoozed_until.clone()),
        snooze_after_task: state.is_some_and(|s| s.snooze_after_task),
        snooze_note: state.and_then(|s| s.snooze_note.clone()),
        read_at: state.and_then(|s| s.read_at.clone()),
        expired_waiting_person: state.is_some_and(|s| s.expired_waiting_person),
    }
}

/// Ensures `msg.kind == KIND_REPLY` or valid DM reply helper for `org-mailbox` integration.
pub fn is_reply_kind(kind: &str) -> bool {
    kind == KIND_REPLY || kind == KIND_MSG
}

/// Returns the chronological latest `limit` (capped at 200) messages in a channel that `caller`
/// is permitted to read — identical visibility to `chat.messages` / `msg list` (`WATCH-10`).
pub fn channel_messages_for_caller(
    read: &impl MessagingRead,
    owner: &Id,
    caller: &Id,
    channel_ref: &str,
    limit: usize,
    now_utc: &str,
) -> Result<(ConversationRecord, Vec<MessageRecord>), ApiError> {
    let conv = resolve_conversation_ref(read, owner, caller, channel_ref, now_utc)?;
    if conv.kind != ConversationKind::Channel {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "channel summarize only operates on channels",
        ));
    }
    let rows = read
        .conversation_message_page(
            &conv.id,
            ConversationMessageFilter::default(),
            true,
            limit.clamp(1, 200),
        )
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read channel messages"))?;
    Ok((conv, rows.into_iter().map(|row| row.message).collect()))
}

/// The caller's new messages in a channel, oldest first, at most `limit` (clamped to
/// `1..=MAX_SUMMARIZE_WINDOW`), with the same visibility as `chat.messages`.
pub fn channel_catchup_for_caller(
    read: &impl MessagingRead,
    owner: &Id,
    caller: &Id,
    channel_ref: &str,
    limit: usize,
    now_utc: &str,
) -> Result<ChannelCatchup, ApiError> {
    let conv = resolve_conversation_ref(read, owner, caller, channel_ref, now_utc)?;
    if conv.kind != ConversationKind::Channel {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "channel summarize only operates on channels",
        ));
    }
    let marker = read
        .read_marker(&conv.id, caller)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read the read marker"))?;
    let bound = marker_anchor(read, &conv.id, marker.as_ref())?;
    let filter = ConversationMessageFilter {
        after_time: bound.time,
        after_position: bound.position.as_ref(),
        skip_sender: Some(caller),
        ..ConversationMessageFilter::default()
    };
    let cap = limit.clamp(1, org_proto::chat::MAX_SUMMARIZE_WINDOW as usize);
    let page = read
        .conversation_message_page(&conv.id, filter, false, cap)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read channel messages"))?;
    let new_total = read
        .count_conversation_messages(&conv.id, filter)
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to count new messages"))?;
    Ok(ChannelCatchup {
        conversation: conv,
        messages: page.into_iter().map(|row| row.message).collect(),
        new_total,
        last_read_message_id: marker.and_then(|m| m.last_read_message_id),
    })
}
