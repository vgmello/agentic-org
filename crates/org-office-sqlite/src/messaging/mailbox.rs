//! Mailbox header pages scoped by recipient, participant, or the authorized organization.

use org_office::messaging::{
    features::to_wire_header,
    ports::{InboxQuery, MailboxHeaderQuery, MailboxMessage},
    records::RecipientStateRecord,
};
use org_proto::msg::{MessageHeader, MessageLifecycleState, KIND_DELIVERY_FAILED, OFFICE_SENDER};
use org_store::{EngineError, Id};
use rusqlite::{types::Value, Connection, Row};

use super::super::organization::{all, number, one, text};
use super::rows::{message_row, recipient_state_at, MSG_SELECT, STATE_SELECT};

mod participant_order;
pub(super) use participant_order::{
    ensure_thread_order as ensure_participant_thread_order,
    has_thread_order as has_participant_thread_order, install as install_participant_order,
};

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

pub(super) fn has_owner_order(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT count(*) = 4 FROM sqlite_schema WHERE name IN
           ('messaging_owner_unread_wire', 'messaging_owner_unread_thread_wire',
            'messaging_owner_unsnoozed_wire', 'messaging_owner_unsnoozed_thread_wire')",
        [],
        |row| row.get(0),
    )
}

/// Index the same lifecycle that owner-wide headers show for each message.
pub(super) fn ensure_owner_order(db: &Connection) -> rusqlite::Result<()> {
    if has_owner_order(db)? {
        return Ok(());
    }
    for flag in ["owner_unread", "owner_unsnoozed"] {
        let has_flag = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messaging_history_order') WHERE name = ?1)",
            [flag],
            |row| row.get::<_, bool>(0),
        )?;
        if !has_flag {
            db.execute_batch(&format!(
                "ALTER TABLE messaging_history_order ADD COLUMN {flag} INTEGER NOT NULL DEFAULT 1
                   CHECK ({flag} IN (0, 1));"
            ))?;
        }
    }
    let first_state = "(SELECT s.state FROM message_recipient_states s
                        WHERE s.organization_id = messaging_history_order.organization_id
                          AND s.message_id = messaging_history_order.message_id
                        ORDER BY s.employee_id LIMIT 1)";
    let update = format!(
        "UPDATE messaging_history_order SET owner_unread = coalesce({first_state}, 'unread') = 'unread',
            owner_unsnoozed = {first_state} IS NOT 'snoozed'"
    );
    let refresh = |record| {
        format!(
            "{update} WHERE organization_id = {record}.organization_id AND message_id = {record}.message_id"
        )
    };
    let new_key = refresh("new");
    let old_key = refresh("old");
    db.execute_batch(&format!(
        "{update};
         CREATE INDEX IF NOT EXISTS messaging_owner_unread_wire
           ON messaging_history_order(organization_id, wire_seq, message_id) WHERE owner_unread = 1;
         CREATE INDEX IF NOT EXISTS messaging_owner_unread_thread_wire
           ON messaging_history_order(organization_id, thread_id, wire_seq, message_id) WHERE owner_unread = 1;
         CREATE INDEX IF NOT EXISTS messaging_owner_unsnoozed_wire
           ON messaging_history_order(organization_id, wire_seq, message_id) WHERE owner_unsnoozed = 1;
         CREATE INDEX IF NOT EXISTS messaging_owner_unsnoozed_thread_wire
           ON messaging_history_order(organization_id, thread_id, wire_seq, message_id) WHERE owner_unsnoozed = 1;
         DROP TRIGGER IF EXISTS messaging_owner_unread_history_insert;
         DROP TRIGGER IF EXISTS messaging_owner_unread_delivery_insert;
         DROP TRIGGER IF EXISTS messaging_owner_unread_delivery_delete;
         DROP TRIGGER IF EXISTS messaging_owner_unread_delivery_update;
         CREATE TRIGGER messaging_owner_unread_history_insert AFTER INSERT ON messaging_history_order
           BEGIN {new_key}; END;
         CREATE TRIGGER messaging_owner_unread_delivery_insert AFTER INSERT ON message_recipient_states
           BEGIN {new_key}; END;
         CREATE TRIGGER messaging_owner_unread_delivery_delete AFTER DELETE ON message_recipient_states
           BEGIN {old_key}; END;
         CREATE TRIGGER messaging_owner_unread_delivery_update
           AFTER UPDATE OF state, organization_id, message_id, employee_id ON message_recipient_states
           WHEN (old.state, old.organization_id, old.message_id, old.employee_id)
              IS NOT (new.state, new.organization_id, new.message_id, new.employee_id)
           BEGIN
             {old_key} AND (old.organization_id, old.message_id) IS NOT (new.organization_id, new.message_id);
             {new_key};
           END;"
    ))
}

pub(super) fn headers(
    db: &Connection,
    scope: &str,
    query: MailboxHeaderQuery<'_>,
) -> Result<Vec<MessageHeader>, EngineError> {
    if let (None, Some(participant)) = (query.inbox, query.participant) {
        return participant_order::headers(db, scope, participant, query);
    }
    let filtered_thread =
        query.thread_id.is_some() && (query.sender.is_some() || query.unread_only);
    let hides_snoozed = !query.include_snoozed && !query.unread_only;
    if let Some(recipient) = query.inbox.filter(|_| filtered_thread || hides_snoozed) {
        return filtered_inbox_headers(db, scope, recipient, query);
    }
    let state_columns = qualified_state_columns();
    let unread_wire = query.unread_only && query.thread_id.is_none();
    let page_source = if query.inbox.is_some() && query.thread_id.is_some() {
        "messaging_recipient_order h INDEXED BY messaging_recipient_thread_wire"
    } else if query.inbox.is_some() {
        match (query.sender.is_some(), unread_wire) {
            (true, true) => {
                "messaging_recipient_order h INDEXED BY messaging_recipient_unread_sender_wire"
            }
            (true, false) => {
                "messaging_recipient_order h INDEXED BY messaging_recipient_sender_wire"
            }
            (false, true) => {
                "messaging_recipient_order h INDEXED BY messaging_recipient_state_wire"
            }
            (false, false) => "messaging_recipient_order h INDEXED BY messaging_recipient_wire",
        }
    } else {
        match (
            query.unread_only,
            query.include_snoozed,
            query.thread_id.is_some(),
        ) {
            (true, _, true) => {
                "messaging_history_order h INDEXED BY messaging_owner_unread_thread_wire"
            }
            (true, _, false) => "messaging_history_order h INDEXED BY messaging_owner_unread_wire",
            (false, false, true) => {
                "messaging_history_order h INDEXED BY messaging_owner_unsnoozed_thread_wire"
            }
            (false, false, false) => {
                "messaging_history_order h INDEXED BY messaging_owner_unsnoozed_wire"
            }
            (false, true, true) => {
                "messaging_history_order h INDEXED BY messaging_mailbox_by_thread"
            }
            (false, true, false) => {
                "messaging_history_order h INDEXED BY messaging_history_by_wire_sequence"
            }
        }
    };
    let mut sql = format!(
        "SELECT {MSG_SELECT}, h.wire_seq, {state_columns}
         FROM {page_source}
         CROSS JOIN messages m ON m.organization_id = h.organization_id AND m.id = h.message_id
         {LOCAL_META_JOIN}"
    );
    let mut values = vec![text(scope)];
    if let Some(inbox) = query.inbox {
        sql.push_str(
            " CROSS JOIN message_recipient_states s
            ON s.organization_id = m.organization_id AND s.message_id = m.id AND s.employee_id = ?2
            WHERE h.organization_id = ?1 AND h.employee_id = ?2",
        );
        if unread_wire {
            sql.push_str(" AND h.state = 'unread'");
        }
        values.push(text(inbox.as_str()));
        if let Some(from) = query.sender {
            if from.is_empty() {
                return Ok(Vec::new());
            }
            sql.push_str(" AND h.sender_employee_id = ?");
            values.push(text(if from == OFFICE_SENDER { "" } else { from }));
        }
    } else {
        sql.push_str(FIRST_RECIPIENT_JOIN);
        sql.push_str(" WHERE h.organization_id = ?1");
        if query.unread_only {
            sql.push_str(" AND h.owner_unread = 1");
        } else if !query.include_snoozed {
            sql.push_str(" AND h.owner_unsnoozed = 1");
        }
    }
    if query.unread_only {
        sql.push_str(if query.inbox.is_some() {
            " AND s.state = 'unread'"
        } else {
            " AND COALESCE(s.state, 'unread') = 'unread'"
        });
    }
    if !query.include_snoozed {
        sql.push_str(" AND s.state IS NOT 'snoozed'");
    }
    if let Some(thread) = query.thread_id {
        sql.push_str(" AND h.thread_id = ?");
        values.push(text(thread));
    }
    page(db, sql, values, query)
}

fn filtered_inbox_headers(
    db: &Connection,
    scope: &str,
    recipient: &Id,
    query: MailboxHeaderQuery<'_>,
) -> Result<Vec<MessageHeader>, EngineError> {
    if query.sender == Some("") {
        return Ok(Vec::new());
    }
    let sender = query
        .sender
        .map(|from| if from == OFFICE_SENDER { "" } else { from });
    let (keys, values) = super::inbox::filtered_wire_page_keys(
        scope,
        recipient,
        InboxQuery {
            state: query.unread_only.then_some(MessageLifecycleState::Unread),
            because: None,
            sender: None,
            thread_id: query.thread_id,
            attachments: Default::default(),
            cursor: query.cursor,
            limit: query.limit,
        },
        sender,
        query.include_snoozed,
    );
    let sql = format!(
        "{keys} SELECT {MSG_SELECT}, h.wire_seq, {} FROM page h
         CROSS JOIN messages m ON m.organization_id = ?1 AND m.id = h.message_id
         {LOCAL_META_JOIN}
         CROSS JOIN message_recipient_states s
           ON s.organization_id = m.organization_id AND s.message_id = m.id AND s.employee_id = ?2",
        qualified_state_columns(),
    );
    page(
        db,
        sql,
        values,
        MailboxHeaderQuery {
            cursor: None,
            ..query
        },
    )
}

fn page(
    db: &Connection,
    mut sql: String,
    mut values: Vec<Value>,
    query: MailboxHeaderQuery<'_>,
) -> Result<Vec<MessageHeader>, EngineError> {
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
