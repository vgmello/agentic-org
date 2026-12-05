//! The chat inbox: matching, ordering and paging of inbox items.

use std::collections::BTreeMap;

use org_proto::chat::{ChatInboxItem, ChatInboxParams, ChatInboxResult};
use org_proto::msg::{
    is_urgent, MessageAudience, MessageLifecycleState, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT,
};
use org_proto::org::MemberKind;
use org_proto::{ApiError, ErrorCode};
use org_store::Id;

use crate::messaging::{
    access::{conversation_audience, sender_member_kind},
    files,
    ports::{InboxDelivery, InboxQuery, MessagingRead},
};

use super::resolve_employee;

fn inbox_item(row: InboxDelivery) -> ChatInboxItem {
    let InboxDelivery {
        delivery: st,
        message: msg,
        local_seq,
    } = row;
    let attachments = files::metas(
        &msg.attachments,
        &msg.created_at,
        msg.sender_employee_id.as_ref(),
    );
    let thread_id = msg.thread_root_id.clone().unwrap_or_else(|| msg.id.clone());
    ChatInboxItem {
        id: msg.id,
        conversation_id: msg.conversation_id.as_str().to_owned(),
        thread_id,
        reply_to: msg.reply_to_message_id,
        from_member_id: msg
            .sender_employee_id
            .map(|i| i.as_str().to_owned())
            .unwrap_or_else(|| "office".into()),
        from_display_name: msg.sender_display_name,
        sender_kind: None,
        audience: None,
        kind: msg.kind.clone(),
        priority: msg.priority,
        urgent: is_urgent(&msg.kind, msg.priority),
        subject: msg.subject,
        created_at: msg.created_at,
        state: st.state,
        triage_gen: st.triage_generation,
        snoozed_until: st.snoozed_until,
        snooze_after_task: st.snooze_after_task,
        snooze_note: st.snooze_note,
        read_at: st.read_at,
        delivered_because: st.delivered_because,
        related_message_ids: st.related_message_ids,
        reason: st.reason,
        local_seq,
        attachments,
    }
}

/// Fingerprint the full ordered snoozed ID list so clients can prove offset pages share it.
fn snoozed_fingerprint(ids: &[String]) -> String {
    let mut ordered_ids = Vec::new();
    for id in ids {
        ordered_ids.extend_from_slice(&(id.len() as u64).to_le_bytes());
        ordered_ids.extend_from_slice(id.as_bytes());
    }
    org_sync_proto::blob_digest(&ordered_ids)
}

pub fn list_chat_inbox(
    read: &impl MessagingRead,
    owner: &Id,
    caller: &Id,
    params: &ChatInboxParams,
) -> Result<ChatInboxResult, ApiError> {
    if params.state == Some(MessageLifecycleState::Unknown) {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "unknown message state filter",
        ));
    }
    let limit = params.limit.unwrap_or(DEFAULT_PAGE_LIMIT);
    if limit == 0 || limit > MAX_PAGE_LIMIT {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "limit must be 1..=100",
        ));
    }
    let storage = |_| ApiError::new(ErrorCode::StorageError, "failed to read inbox");
    let employees = read.employees().map_err(storage)?;
    let from_filter = match &params.from {
        Some(from) => Some(resolve_employee(&employees, owner, from)?.id.clone()),
        None => None,
    };
    let limit = limit as usize;
    let query = InboxQuery {
        state: params
            .state
            .or_else(|| (!params.include_all).then_some(MessageLifecycleState::Unread)),
        because: params.because,
        sender: from_filter.as_ref(),
        thread_id: params.thread_id.as_deref(),
        attachments: org_proto::attachments::AttachmentFilter::new(
            params.has_image,
            params.has_file,
        ),
        exclude_plain_chat: params.exclude_plain_chat,
        cursor: params.cursor,
        limit: limit + 1,
    };
    let page = read.inbox_page(caller, query).map_err(storage)?;
    let snoozed = params.state == Some(MessageLifecycleState::Snoozed);
    let more = page.len() > limit;
    // An unpaged first page is the whole ordered list. Otherwise the same read
    // snapshot lists every matching ID for the fingerprint.
    let snoozed_snapshot = match (snoozed, params.cursor.unwrap_or(0), more) {
        (false, _, _) => None,
        (true, 0, false) => {
            let ids: Vec<_> = page.iter().map(|row| row.message.id.clone()).collect();
            Some(snoozed_fingerprint(&ids))
        }
        (true, _, _) => {
            let ids = read.snoozed_inbox_order(caller, query).map_err(storage)?;
            Some(snoozed_fingerprint(&ids))
        }
    };
    let kinds: BTreeMap<_, _> = employees.iter().map(|e| (e.id.as_str(), e.kind)).collect();
    let kind_of = |id: &str| kinds.get(id).copied();
    let mut audiences = BTreeMap::new();
    let mut items = Vec::with_capacity(page.len().min(limit));
    for row in page.into_iter().take(limit) {
        let sender = row.message.sender_employee_id.as_ref().map(Id::as_str);
        let sk = sender_member_kind(sender, owner.as_str(), kind_of);
        let cid = &row.message.conversation_id;
        let aud = match (sk, audiences.get(cid).copied()) {
            (Some(MemberKind::Person), _) => MessageAudience::Human,
            (_, Some(cached)) => cached,
            (_, None) => {
                let conv = read.conversation(cid).map_err(storage)?;
                let a = conversation_audience(conv.as_ref(), sk, owner.as_str(), kind_of);
                audiences.insert(cid.clone(), a);
                a
            }
        };
        let mut item = inbox_item(row);
        item.sender_kind = sk;
        item.audience = Some(aud);
        items.push(item);
    }
    let next_cursor = if !more {
        None
    } else if snoozed {
        Some(
            params
                .cursor
                .unwrap_or(0)
                .saturating_add(items.len() as u64),
        )
    } else {
        items.last().map(|item| item.local_seq)
    };
    Ok(ChatInboxResult {
        items,
        snoozed_snapshot,
        next_cursor,
    })
}
