//! Derived order for a participant's mailbox across all threads.

use org_office::messaging::ports::MailboxHeaderQuery;
use org_proto::msg::MessageHeader;
use org_store::{EngineError, Id};
use rusqlite::Connection;

use super::{
    page, qualified_state_columns, text, FIRST_RECIPIENT_JOIN, LOCAL_META_JOIN, MSG_SELECT,
};

pub(in crate::messaging) fn install(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(&format!(
        "CREATE TABLE messaging_mailbox_participants (
           organization_id TEXT NOT NULL,
           participant_id TEXT NOT NULL,
           wire_seq INTEGER NOT NULL,
           message_id TEXT NOT NULL,
           thread_id TEXT NOT NULL,
           recipient_state TEXT,
           PRIMARY KEY(organization_id, message_id, participant_id),
           FOREIGN KEY(organization_id, message_id)
             REFERENCES messaging_history_order(organization_id, message_id)
             ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
         ) STRICT, WITHOUT ROWID;
         CREATE INDEX messaging_mailbox_participants_by_page
           ON messaging_mailbox_participants(organization_id, participant_id, wire_seq, message_id);
         CREATE INDEX messaging_mailbox_participants_unread
           ON messaging_mailbox_participants(organization_id, participant_id, wire_seq, message_id)
           WHERE recipient_state = 'unread' OR recipient_state IS NULL;
         CREATE INDEX messaging_mailbox_participants_unsnoozed
           ON messaging_mailbox_participants(organization_id, participant_id, wire_seq, message_id)
           WHERE recipient_state IS NOT 'snoozed';
         CREATE INDEX messaging_mailbox_participants_thread_by_page
           ON messaging_mailbox_participants(organization_id, participant_id, thread_id, wire_seq, message_id);
         CREATE INDEX messaging_mailbox_participants_thread_unread
           ON messaging_mailbox_participants(organization_id, participant_id, thread_id, wire_seq, message_id)
           WHERE recipient_state = 'unread' OR recipient_state IS NULL;
         CREATE INDEX messaging_mailbox_participants_thread_unsnoozed
           ON messaging_mailbox_participants(organization_id, participant_id, thread_id, wire_seq, message_id)
           WHERE recipient_state IS NOT 'snoozed';
         CREATE VIEW messaging_mailbox_participant_rows AS
         SELECT h.organization_id,
                CASE side.is_recipient
                  WHEN 1 THEN coalesce(s.employee_id, m.conversation_id)
                  ELSE coalesce(m.sender_employee_id, 'office')
                END AS participant_id,
                h.wire_seq, h.message_id, h.thread_id, s.state AS recipient_state
         FROM messaging_history_order h
         JOIN messages m ON m.organization_id = h.organization_id AND m.id = h.message_id
         {FIRST_RECIPIENT_JOIN}
         CROSS JOIN (SELECT 0 AS is_recipient UNION ALL SELECT 1) side
         WHERE side.is_recipient = 0 OR
           coalesce(s.employee_id, m.conversation_id) IS NOT coalesce(m.sender_employee_id, 'office');
         INSERT INTO messaging_mailbox_participants
           SELECT * FROM messaging_mailbox_participant_rows;"
    ))?;
    for (trigger, event, condition) in [
        ("history_insert", "INSERT", ""),
        (
            "history_update",
            "UPDATE OF wire_seq, thread_id",
            "WHEN (new.wire_seq, new.thread_id) IS NOT (old.wire_seq, old.thread_id)",
        ),
    ] {
        install_refresh(
            db,
            trigger,
            event,
            "messaging_history_order",
            "new",
            "message_id",
            condition,
        )?;
    }
    install_refresh(
        db,
        "message",
        "UPDATE OF sender_employee_id, conversation_id",
        "messages",
        "new",
        "id",
        "WHEN (new.sender_employee_id, new.conversation_id)
           IS NOT (old.sender_employee_id, old.conversation_id)",
    )?;
    for (trigger, event, row, state_changed) in [
        ("insert", "INSERT", "new", ""),
        (
            "update",
            "UPDATE OF state",
            "new",
            "new.state IS NOT old.state AND",
        ),
        ("delete", "DELETE", "old", ""),
    ] {
        // Secondary recipients do not control which mailbox gets the header or its state.
        let first = format!(
            "WHEN {state_changed} NOT EXISTS (
               SELECT 1 FROM message_recipient_states
                WHERE organization_id = {row}.organization_id
                  AND message_id = {row}.message_id AND employee_id < {row}.employee_id)"
        );
        install_refresh(
            db,
            &format!("recipient_{trigger}"),
            event,
            "message_recipient_states",
            row,
            "message_id",
            &first,
        )?;
    }
    Ok(())
}

pub(in crate::messaging) fn has_thread_order(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'messaging_mailbox_participants_thread_by_page')",
        [],
        |row| row.get(0),
    )
}

pub(in crate::messaging) fn ensure_thread_order(db: &Connection) -> rusqlite::Result<()> {
    if has_thread_order(db)? {
        return Ok(());
    }
    db.execute_batch(
        "DROP TRIGGER IF EXISTS messaging_mailbox_participants_history_insert;
         DROP TRIGGER IF EXISTS messaging_mailbox_participants_history_update;
         DROP TRIGGER IF EXISTS messaging_mailbox_participants_message;
         DROP TRIGGER IF EXISTS messaging_mailbox_participants_recipient_insert;
         DROP TRIGGER IF EXISTS messaging_mailbox_participants_recipient_update;
         DROP TRIGGER IF EXISTS messaging_mailbox_participants_recipient_delete;
         DROP VIEW IF EXISTS messaging_mailbox_participant_rows;
         DROP TABLE IF EXISTS messaging_mailbox_participants;",
    )?;
    install(db)
}

fn install_refresh(
    db: &Connection,
    trigger: &str,
    event: &str,
    table: &str,
    row: &str,
    id: &str,
    condition: &str,
) -> rusqlite::Result<()> {
    let key = format!("organization_id = {row}.organization_id AND message_id = {row}.{id}");
    db.execute_batch(&format!(
        "CREATE TRIGGER messaging_mailbox_participants_{trigger} AFTER {event} ON {table}
         {condition}
         BEGIN
           DELETE FROM messaging_mailbox_participants WHERE {key};
           INSERT INTO messaging_mailbox_participants
             SELECT * FROM messaging_mailbox_participant_rows WHERE {key};
         END;"
    ))
}

pub(super) fn headers(
    db: &Connection,
    scope: &str,
    participant: &Id,
    query: MailboxHeaderQuery<'_>,
) -> Result<Vec<MessageHeader>, EngineError> {
    let (index, filter) = if query.unread_only {
        (
            "unread",
            " AND (h.recipient_state = 'unread' OR h.recipient_state IS NULL)
              AND coalesce(s.state, 'unread') = 'unread'",
        )
    } else if !query.include_snoozed {
        (
            "unsnoozed",
            " AND h.recipient_state IS NOT 'snoozed' AND s.state IS NOT 'snoozed'",
        )
    } else {
        ("by_page", "")
    };
    let mut values = vec![text(scope), text(participant.as_str())];
    let (index_prefix, thread_filter) = if let Some(thread) = query.thread_id {
        values.push(text(thread));
        (
            "messaging_mailbox_participants_thread",
            " AND h.thread_id = ?3",
        )
    } else {
        ("messaging_mailbox_participants", "")
    };
    let sql = format!(
        "SELECT {MSG_SELECT}, h.wire_seq, {}
         FROM messaging_mailbox_participants h INDEXED BY {index_prefix}_{index}
         CROSS JOIN messages m ON m.organization_id = h.organization_id AND m.id = h.message_id
         {LOCAL_META_JOIN}
         {FIRST_RECIPIENT_JOIN}
         WHERE h.organization_id = ?1 AND h.participant_id = ?2
         AND (coalesce(m.sender_employee_id, 'office') = ?2
              OR coalesce(s.employee_id, m.conversation_id) = ?2)
         {filter}{thread_filter}",
        qualified_state_columns(),
    );
    page(db, sql, values, query)
}
