//! Counts and latest-message metadata for visible conversations in the protected projection.

use std::collections::BTreeMap;

use org_office::messaging::ports::ConversationActivity;
use org_store::{EngineError, Id};
use rusqlite::Connection;

use super::super::organization::{all, id, number, text};

/// Count from small per-sender rows when no watermark applies. A marked conversation uses
/// its ordered covering index because the count must exclude both older and self-sent posts.
pub(super) fn install_counts(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE messaging_conversation_senders (
           organization_id TEXT NOT NULL,
           conversation_id TEXT NOT NULL,
           sender_employee_id TEXT NOT NULL,
           total INTEGER NOT NULL CHECK (total > 0),
           PRIMARY KEY (organization_id, conversation_id, sender_employee_id)
         ) STRICT, WITHOUT ROWID;
         INSERT INTO messaging_conversation_senders
           SELECT organization_id, conversation_id, sender_employee_id, count(*)
             FROM messaging_history_order GROUP BY organization_id, conversation_id, sender_employee_id;",
    )?;
    let add = "INSERT INTO messaging_conversation_senders VALUES
               (new.organization_id, new.conversation_id, new.sender_employee_id, 1)
               ON CONFLICT (organization_id, conversation_id, sender_employee_id)
               DO UPDATE SET total = total + 1;";
    let old_sender =
        "organization_id = old.organization_id AND conversation_id = old.conversation_id
                      AND sender_employee_id = old.sender_employee_id";
    let remove = format!(
        "DELETE FROM messaging_conversation_senders WHERE {old_sender} AND total = 1;
         UPDATE messaging_conversation_senders SET total = total - 1 WHERE {old_sender};"
    );
    db.execute_batch(&format!(
        "CREATE TRIGGER messaging_count_insert AFTER INSERT ON messaging_history_order
           BEGIN {add} END;
         CREATE TRIGGER messaging_count_delete AFTER DELETE ON messaging_history_order
           BEGIN {remove} END;
         CREATE TRIGGER messaging_count_move AFTER UPDATE OF conversation_id, sender_employee_id
           ON messaging_history_order
           WHEN old.conversation_id IS NOT new.conversation_id
             OR old.sender_employee_id IS NOT new.sender_employee_id
           BEGIN {remove} {add} END;"
    ))
}

pub(super) fn conversation_activity(
    db: &Connection,
    scope: &str,
    conversation_ids: &[Id],
    viewer: &Id,
) -> Result<BTreeMap<Id, ConversationActivity>, EngineError> {
    if conversation_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ids =
        serde_json::to_string(conversation_ids).expect("conversation IDs serialize as strings");
    // Split a resolved marker into disjoint ranges. With a correlated row-value bound,
    // SQLite can seek the timestamp but may walk all sequences with the same timestamp.
    let rows = all(
        db,
        r#"SELECT wanted.value,
               (SELECT count(*) FROM message_recipient_states s
                WHERE s.organization_id = ?1 AND s.conversation_id = wanted.value
                  AND s.employee_id = ?2 AND s.state = 'unread'),
               CASE WHEN anchor.message_id IS NULL AND marker.read_at IS NULL THEN (
                 SELECT coalesce(sum(total), 0) FROM messaging_conversation_senders
                 WHERE organization_id = ?1 AND conversation_id = wanted.value AND sender_employee_id != ?2
               ) ELSE (
                 SELECT coalesce(sum((
                   SELECT count(*) FROM messaging_history_order h INDEXED BY messaging_history_sender_order
                    WHERE h.organization_id = senders.organization_id
                      AND h.conversation_id = senders.conversation_id
                      AND h.sender_employee_id = senders.sender_employee_id
                      AND h.created_at > coalesce(anchor.created_at, marker.read_at)
                 ) + CASE WHEN anchor.message_id IS NULL THEN 0 ELSE (
                   SELECT count(*) FROM messaging_history_order h INDEXED BY messaging_history_sender_order
                    WHERE h.organization_id = senders.organization_id
                      AND h.conversation_id = senders.conversation_id
                      AND h.sender_employee_id = senders.sender_employee_id
                      AND h.created_at = anchor.created_at AND h.local_seq > anchor.local_seq
                 ) + (
                   SELECT count(*) FROM messaging_history_order h INDEXED BY messaging_history_sender_order
                    WHERE h.organization_id = senders.organization_id
                      AND h.conversation_id = senders.conversation_id
                      AND h.sender_employee_id = senders.sender_employee_id
                      AND h.created_at = anchor.created_at AND h.local_seq = anchor.local_seq
                      AND h.message_id > anchor.message_id
                 ) END), 0) FROM messaging_conversation_senders senders
                  WHERE senders.organization_id = ?1 AND senders.conversation_id = wanted.value
                    AND senders.sender_employee_id != ?2
               ) END,
               marker.last_read_message_id, marker.read_at, latest.message_id, latest.created_at
          FROM json_each(?3) wanted
          LEFT JOIN conversation_read_markers marker
            ON marker.organization_id = ?1 AND marker.conversation_id = wanted.value
           AND marker.viewer_employee_id = ?2
          LEFT JOIN messaging_history_order anchor
            ON anchor.organization_id = ?1 AND anchor.conversation_id = wanted.value
           AND anchor.message_id = marker.last_read_message_id
          LEFT JOIN messaging_history_order latest ON latest.organization_id = ?1 AND latest.message_id = (
              SELECT h.message_id FROM messaging_history_order h
              WHERE h.organization_id = ?1 AND h.conversation_id = wanted.value
              ORDER BY h.created_at DESC, h.local_seq DESC, h.message_id DESC LIMIT 1
          )"#,
        vec![text(scope), text(viewer.as_str()), text(&ids)],
        |row| {
            Ok((
                id(row, 0)?,
                ConversationActivity {
                    unread_count: number(row, 1)?,
                    new_message_count: number(row, 2)?,
                    last_read_message_id: row.get(3)?,
                    last_read_at: row.get(4)?,
                    last_message_id: row.get(5)?,
                    last_message_at: row.get(6)?,
                },
            ))
        },
    )?;
    Ok(rows.into_iter().collect())
}
