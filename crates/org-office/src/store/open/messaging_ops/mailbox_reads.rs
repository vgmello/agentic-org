//! `org-mailbox` storage reads: one message, unread peeks, headers, ask replies and snooze
//! deadlines.

use org_proto::msg::HeaderPage;
use org_store::{Id, StoreError};

use crate::messaging::ports::{MailboxHeaderQuery, MailboxMessage};
use crate::store::open::ReadOp;
use crate::tasks::ports::TasksRead;

use super::mailbox_commit::{stored_from_records, stored_with_audience, MailboxStored};

fn mailbox_stored(row: MailboxMessage) -> MailboxStored {
    stored_from_records(&row.message, row.first_recipient.as_ref(), row.local_seq)
}

pub struct GetMailboxMessageRead(pub String, pub Id);

impl ReadOp for GetMailboxMessageRead {
    type Out = Option<MailboxStored>;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        Ok(snapshot.mailbox_message(&self.0)?.map(|r| {
            stored_with_audience(
                snapshot,
                &self.1,
                &r.message,
                r.first_recipient.as_ref(),
                r.local_seq,
            )
        }))
    }
}

#[derive(Debug, Clone)]
pub struct PeekUnreadOut {
    pub message: Option<MailboxStored>,
    pub expired_ids: Vec<String>,
}

pub struct PeekUnreadRead {
    pub to_member_id: Id,
    pub owner: Id,
    pub from_member_id: Option<String>,
    pub urgent_only: bool,
    pub after_seq: Option<u64>,
    pub now_utc: String,
}

impl ReadOp for PeekUnreadRead {
    type Out = PeekUnreadOut;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let result = snapshot.peek_unread(
            &self.to_member_id,
            &self.owner,
            self.from_member_id.as_deref(),
            self.urgent_only,
            self.after_seq,
            &self.now_utc,
        )?;
        Ok(PeekUnreadOut {
            message: result
                .current
                .map(|row| stored_from_records(&row.message, Some(&row.delivery), row.local_seq)),
            expired_ids: result.expired_ids,
        })
    }
}

pub struct ListMailboxHeadersRead {
    pub scope_inbox: Option<Id>,
    pub scope_participant: Option<Id>,
    pub from_member_id: Option<String>,
    pub thread_id: Option<String>,
    pub unread_only: bool,
    pub include_snoozed: bool,
    pub cursor: Option<u64>,
    pub limit: u32,
}

impl ReadOp for ListMailboxHeadersRead {
    type Out = HeaderPage;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let limit = self.limit as usize;
        let mut headers = snapshot.mailbox_headers(MailboxHeaderQuery {
            inbox: self.scope_inbox.as_ref(),
            participant: self.scope_participant.as_ref(),
            sender: self.from_member_id.as_deref(),
            thread_id: self.thread_id.as_deref(),
            unread_only: self.unread_only,
            include_snoozed: self.include_snoozed,
            cursor: self.cursor,
            limit: limit.saturating_add(1),
        })?;
        let more = headers.len() > limit;
        headers.truncate(limit);
        let next_cursor = if more {
            headers.last().map(|header| header.local_seq)
        } else {
            None
        };
        Ok(HeaderPage {
            headers,
            next_cursor,
        })
    }
}

pub struct FindReplyForAskRead {
    pub ask_id: String,
    pub responder_id: String,
}

impl ReadOp for FindReplyForAskRead {
    type Out = Option<MailboxStored>;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        Ok(snapshot
            .mailbox_reply_for_ask(&self.ask_id, &self.responder_id)?
            .map(mailbox_stored))
    }
}

pub struct ListActiveSnoozeDeadlinesRead;

impl ReadOp for ListActiveSnoozeDeadlinesRead {
    type Out = Vec<(String, String, String)>;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let mut out = Vec::new();
        for st in snapshot.snoozed_recipient_states()? {
            if let Some(at) = st.snoozed_until {
                out.push((st.message_id, st.employee_id.as_str().to_owned(), at));
            }
        }
        Ok(out)
    }
}
