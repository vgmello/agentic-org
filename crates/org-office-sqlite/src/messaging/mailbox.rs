//! Mailbox header pages scoped by recipient, participant, or the authorized organization.

use org_office::messaging::{
    features::to_wire_header,
    ports::{MailboxHeaderQuery, MailboxMessage},
    records::RecipientStateRecord,
};
use org_proto::msg::{MessageHeader, KIND_DELIVERY_FAILED, OFFICE_SENDER};
use org_store::EngineError;
use rusqlite::{types::Value, Connection, Row};

use super::super::organization::{all, number, one, text};
use super::rows::{message_row, recipient_state_at, MSG_SELECT, STATE_SELECT};

const FIRST_RECIPIENT_JOIN: &str = " LEFT JOIN message_recipient_states s
    ON s.organization_id = m.organization_id AND s.message_id = m.id AND s.employee_id = (
        SELECT s1.employee_id FROM message_recipient_states s1
        WHERE s1.organization_id = m.organization_id AND s1.message_id = m.id
        ORDER BY s1.employee_id LIMIT 1
    )";
const LOCAL_META_JOIN: &str = " LEFT JOIN messaging_local_meta lm
    ON lm.organization_id = m.organization_id AND lm.message_id = m.id";

fn qualified_state_columns() -> String {
    STATE_SELECT
        .split(',')
        .map(|col| format!("s.{}", col.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn first_recipient(row: &Row<'_>) -> rusqlite::Result<Option<RecipientStateRecord>> {
    let employee: Option<String> = row.get(29)?;
    employee.map(|_| recipient_state_at(row, 26)).transpose()
}

fn mailbox_message(row: &Row<'_>) -> rusqlite::Result<MailboxMessage> {
    Ok(MailboxMessage {
        message: message_row(row)?,
        first_recipient: first_recipient(row)?,
        local_seq: number(row, 25)?,
    })
}

pub(super) fn message(
    db: &Connection,
    scope: &str,
    message_id: &str,
) -> Result<Option<MailboxMessage>, EngineError> {
    let sql = format!(
        "SELECT {MSG_SELECT}, coalesce(lm.local_seq, m.origin_sequence), {}
         FROM messages m {LOCAL_META_JOIN} {FIRST_RECIPIENT_JOIN}
         WHERE m.organization_id = ?1 AND m.id = ?2",
        qualified_state_columns()
    );
    one(
        db,
        &sql,
        vec![text(scope), text(message_id)],
        mailbox_message,
    )
}

pub(super) fn reply_for_ask(
    db: &Connection,
    scope: &str,
    message_id: &str,
    responder: &str,
) -> Result<Option<MailboxMessage>, EngineError> {
    let sql = format!(
        "SELECT {MSG_SELECT}, coalesce(lm.local_seq, m.origin_sequence), {}
         FROM messages m
         JOIN messages ask ON ask.organization_id = m.organization_id AND ask.id = ?2
         {LOCAL_META_JOIN} {FIRST_RECIPIENT_JOIN}
         WHERE m.organization_id = ?1 AND m.reply_to_message_id = ?2
           AND s.employee_id = coalesce(ask.sender_employee_id, ?4)
           AND (coalesce(m.sender_employee_id, ?4) = ?3
                OR (coalesce(m.sender_employee_id, ?4) = ?4 AND m.kind = ?5))
         ORDER BY coalesce(lm.local_seq, 0), m.created_at, m.id LIMIT 1",
        qualified_state_columns()
    );
    one(
        db,
        &sql,
        vec![
            text(scope),
            text(message_id),
            text(responder),
            text(OFFICE_SENDER),
            text(KIND_DELIVERY_FAILED),
        ],
        mailbox_message,
    )
}

pub(super) fn headers(
    db: &Connection,
    scope: &str,
    query: MailboxHeaderQuery<'_>,
) -> Result<Vec<MessageHeader>, EngineError> {
    let state_columns = qualified_state_columns();
    let history_index = if query.thread_id.is_some() {
        " INDEXED BY messaging_mailbox_by_thread"
    } else {
        ""
    };
    let mut sql = format!(
        "SELECT {MSG_SELECT}, h.wire_seq, {state_columns}
         FROM messaging_history_order h{history_index}
         JOIN messages m ON m.organization_id = h.organization_id AND m.id = h.message_id
         {LOCAL_META_JOIN}"
    );
    let mut values = vec![text(scope)];
    if let Some(inbox) = query.inbox {
        sql.push_str(
            " JOIN message_recipient_states s
            ON s.organization_id = m.organization_id AND s.message_id = m.id AND s.employee_id = ?2
            WHERE h.organization_id = ?1",
        );
        values.push(text(inbox.as_str()));
        if let Some(from) = query.sender {
            sql.push_str(" AND COALESCE(m.sender_employee_id, 'office') = ?");
            values.push(text(from));
        }
    } else {
        sql.push_str(FIRST_RECIPIENT_JOIN);
        sql.push_str(" WHERE h.organization_id = ?1");
        if let Some(participant) = query.participant {
            // For a known thread, seek that thread and apply the same participant predicate
            // there. Building the participant's full candidate set would defeat the seek.
            if query.thread_id.is_none() {
                sql.push_str(
                    " AND h.message_id IN (
                        SELECT sent.id FROM messages sent
                        WHERE sent.organization_id = ?1 AND sent.sender_employee_id = ?2
                        UNION
                        SELECT sent.id FROM messages sent
                        WHERE sent.organization_id = ?1 AND sent.sender_employee_id IS NULL AND ?2 = 'office'
                        UNION
                        SELECT received.message_id FROM message_recipient_states received
                        WHERE received.organization_id = ?1 AND received.employee_id = ?2
                        UNION
                        SELECT fallback.id FROM messages fallback
                        WHERE fallback.organization_id = ?1 AND fallback.conversation_id = ?2
                    )",
                );
            }
            sql.push_str(
                " AND (coalesce(m.sender_employee_id, 'office') = ?2
                     OR coalesce(s.employee_id, m.conversation_id) = ?2)",
            );
            values.push(text(participant.as_str()));
        }
    }
    if query.unread_only {
        sql.push_str(" AND COALESCE(s.state, 'unread') = 'unread'");
    }
    if !query.include_snoozed {
        sql.push_str(" AND s.state IS NOT 'snoozed'");
    }
    if let Some(thread) = query.thread_id {
        sql.push_str(" AND h.thread_id = ?");
        values.push(text(thread));
    }
    if let Some(before) = query.cursor.and_then(|cursor| i64::try_from(cursor).ok()) {
        sql.push_str(" AND h.wire_seq < ?");
        values.push(Value::Integer(before));
    }
    sql.push_str(" ORDER BY h.wire_seq DESC, h.message_id DESC LIMIT ?");
    values.push(Value::Integer(
        i64::try_from(query.limit).unwrap_or(i64::MAX),
    ));
    all(db, &sql, values, |row| {
        let msg = message_row(row)?;
        let seq = number(row, 25)?;
        let recipient = first_recipient(row)?;
        Ok(to_wire_header(&msg, recipient.as_ref(), seq))
    })
}
