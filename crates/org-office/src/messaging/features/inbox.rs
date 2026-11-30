//! The chat inbox: matching, ordering and paging of inbox items.

use org_proto::chat::{ChatInboxItem, ChatInboxParams, ChatInboxResult};
use org_proto::msg::{is_urgent, MessageLifecycleState, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT};
use org_proto::{ApiError, ErrorCode};
use org_store::Id;

use crate::messaging::{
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
    let from_filter = match &params.from {
        Some(from) => {
            let employees = read
                .employees()
                .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read employees"))?;
            Some(resolve_employee(&employees, owner, from)?.id.clone())
        }
        None => None,
    };
    let limit = limit as usize;
    let page = read
        .inbox_page(
            caller,
            InboxQuery {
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
                cursor: params.cursor,
                limit: limit + 1,
            },
        )
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "failed to read inbox"))?;
    let more = page.len() > limit;
    let items: Vec<_> = page.into_iter().take(limit).map(inbox_item).collect();
    let next_cursor = if !more {
        None
    } else if params.state == Some(MessageLifecycleState::Snoozed) {
        Some(
            params
                .cursor
                .unwrap_or(0)
                .saturating_add(items.len() as u64),
        )
    } else {
        items.last().map(|item| item.local_seq)
    };
    Ok(ChatInboxResult { items, next_cursor })
}
