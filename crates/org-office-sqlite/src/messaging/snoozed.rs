//! Deadline-ordered keys for the protected snoozed inbox projection.

use org_office::messaging::{ports::InboxQuery, records::delivered_because_str};
use org_store::{EngineError, Id};
use rusqlite::{types::Value, Connection};

use super::super::organization::{one, text};

const ORDER: &str = "has_deadline DESC, deadline_ms, wire_seq DESC, message_id DESC";
pub(super) const LEGACY: &str = "(pending = 1 OR (has_deadline = 1 AND deadline_ms IS NULL))";

pub(super) fn has_order(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'messaging_snoozed_by_deadline')",
        [],
        |row| row.get(0),
    )
}

pub(super) fn install(db: &Connection) -> rusqlite::Result<()> {
    if has_order(db)? {
        return Ok(());
    }
    let projection = "SELECT s.organization_id, s.employee_id, s.message_id, h.wire_seq,
             s.delivered_because, h.sender_employee_id, h.thread_id, h.has_image + 2 * h.has_file,
             s.snoozed_until IS NOT NULL, NULL, s.snoozed_until IS NOT NULL
          FROM message_recipient_states s JOIN messaging_history_order h
            ON h.organization_id = s.organization_id AND h.message_id = s.message_id
          WHERE s.state = 'snoozed'";
    let from_delivery = format!(
        "INSERT OR IGNORE INTO messaging_snoozed_order {projection}
           AND (s.organization_id, s.employee_id, s.message_id) =
               (new.organization_id, new.employee_id, new.message_id);"
    );
    db.execute_batch(&format!(
        "DROP TRIGGER IF EXISTS messaging_snoozed_delivery_insert;
         DROP TRIGGER IF EXISTS messaging_snoozed_delivery_update;
         DROP TRIGGER IF EXISTS messaging_snoozed_history_insert;
         DROP TRIGGER IF EXISTS messaging_snoozed_history_update;
         DROP TABLE IF EXISTS messaging_snoozed_order;
         CREATE TABLE messaging_snoozed_order (
             organization_id TEXT NOT NULL,
             employee_id TEXT NOT NULL,
             message_id TEXT NOT NULL,
             wire_seq INTEGER NOT NULL,
             delivered_because TEXT,
             sender_employee_id TEXT NOT NULL,
             thread_id TEXT NOT NULL,
             attachment_flags INTEGER NOT NULL,
             has_deadline INTEGER NOT NULL,
             deadline_ms INTEGER,
             pending INTEGER NOT NULL,
             PRIMARY KEY (organization_id, employee_id, message_id),
             FOREIGN KEY (organization_id, message_id, employee_id)
                REFERENCES message_recipient_states(organization_id, message_id, employee_id)
                ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
             FOREIGN KEY (organization_id, message_id)
                REFERENCES messaging_history_order(organization_id, message_id)
                ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
         ) STRICT, WITHOUT ROWID;
         INSERT INTO messaging_snoozed_order {projection};
         CREATE INDEX messaging_snoozed_by_message
           ON messaging_snoozed_order(organization_id, message_id);
         CREATE INDEX messaging_snoozed_by_deadline
           ON messaging_snoozed_order(organization_id, employee_id, {ORDER});
         CREATE INDEX messaging_snoozed_pending ON messaging_snoozed_order(pending) WHERE pending = 1;
         CREATE INDEX messaging_snoozed_legacy
           ON messaging_snoozed_order(organization_id, employee_id) WHERE {LEGACY};
         CREATE TRIGGER messaging_snoozed_delivery_insert AFTER INSERT ON message_recipient_states
           WHEN new.state = 'snoozed' BEGIN {from_delivery} END;
         CREATE TRIGGER messaging_snoozed_delivery_update
           AFTER UPDATE OF state, snoozed_until, delivered_because, employee_id ON message_recipient_states
           WHEN (new.state = 'snoozed' OR old.state = 'snoozed')
            AND (new.state, new.snoozed_until, new.delivered_because, new.employee_id)
             IS NOT (old.state, old.snoozed_until, old.delivered_because, old.employee_id)
           BEGIN
             DELETE FROM messaging_snoozed_order WHERE (organization_id, employee_id, message_id)
                 IN ((old.organization_id, old.employee_id, old.message_id),
                     (new.organization_id, new.employee_id, new.message_id));
             {from_delivery}
           END;
         CREATE TRIGGER messaging_snoozed_history_insert AFTER INSERT ON messaging_history_order
           BEGIN
             INSERT OR IGNORE INTO messaging_snoozed_order {projection}
              AND (s.organization_id, s.message_id) = (new.organization_id, new.message_id);
           END;
         CREATE TRIGGER messaging_snoozed_history_update
           AFTER UPDATE OF wire_seq, sender_employee_id, thread_id, has_image, has_file ON messaging_history_order
           WHEN (new.wire_seq, new.sender_employee_id, new.thread_id, new.has_image, new.has_file)
             IS NOT (old.wire_seq, old.sender_employee_id, old.thread_id, old.has_image, old.has_file)
           BEGIN
             UPDATE messaging_snoozed_order SET wire_seq = new.wire_seq,
                 sender_employee_id = new.sender_employee_id, thread_id = new.thread_id,
                 attachment_flags = new.has_image + 2 * new.has_file
              WHERE (organization_id, message_id) = (new.organization_id, new.message_id);
           END;"
    ))?;
    for (name, prefix) in [
        ("flags", ""),
        ("sender_flags", "sender_employee_id, "),
        ("thread_flags", "thread_id, "),
        ("thread_sender_flags", "thread_id, sender_employee_id, "),
    ] {
        db.execute_batch(&format!(
            "CREATE INDEX messaging_snoozed_by_{name} ON messaging_snoozed_order
                 (organization_id, employee_id, {prefix}delivered_because, attachment_flags, {ORDER});"
        ))?;
    }
    Ok(())
}

/// The exact parser is query-only. Run it on changed deadlines before publishing the transaction.
pub(crate) fn classify(db: &Connection) -> rusqlite::Result<()> {
    db.prepare_cached(
        "UPDATE messaging_snoozed_order AS p INDEXED BY messaging_snoozed_pending
           SET deadline_ms = (SELECT rfc3339_ms(s.snoozed_until) FROM message_recipient_states s
                 WHERE (s.organization_id, s.employee_id, s.message_id) =
                       (p.organization_id, p.employee_id, p.message_id)), pending = 0
           WHERE pending = 1",
    )?
    .execute([])?;
    Ok(())
}

/// Return the indexed page keys, or let the caller use the legacy mixed comparison.
pub(super) fn page_keys(
    db: &Connection,
    scope: &str,
    employee: &Id,
    query: InboxQuery<'_>,
) -> Result<Option<(String, Vec<Value>)>, EngineError> {
    let mut values = vec![text(scope), text(employee.as_str())];
    let mut bounds = "p.organization_id = ?1 AND p.employee_id = ?2".to_owned();
    for (column, value) in [
        ("thread_id", query.thread_id),
        ("sender_employee_id", query.sender.map(Id::as_str)),
    ] {
        if let Some(value) = value {
            values.push(text(value));
            bounds.push_str(&format!(" AND p.{column} = ?{}", values.len()));
        }
    }
    let mut group_filters = String::new();
    let mut groups = None;
    if values.len() > 2 || query.because.is_some() || !query.attachments.is_none() {
        let reasons = match query.because {
            Some(reason) => serde_json::json!([delivered_because_str(reason)]),
            None => serde_json::json!([
                null,
                "addressed",
                "mention",
                "thread_reply",
                "answer_candidate",
            ]),
        };
        let flags: Vec<_> = (0..4)
            .filter(|&flag| {
                query
                    .attachments
                    .has_image
                    .is_none_or(|want| want == (flag & 1 != 0))
                    && query
                        .attachments
                        .has_file
                        .is_none_or(|want| want == (flag & 2 != 0))
            })
            .collect();
        values.push(Value::Text(reasons.to_string()));
        let reasons_arg = values.len();
        values.push(Value::Text(serde_json::json!(flags).to_string()));
        let flags_arg = values.len();
        group_filters = format!(
            " AND EXISTS(SELECT 1 FROM json_each(?{reasons_arg}) WHERE p.delivered_because IS value)
              AND p.attachment_flags IN (SELECT value FROM json_each(?{flags_arg}))"
        );
        groups = Some((reasons_arg, flags_arg));
    }
    let legacy = one(
        db,
        &format!(
            "SELECT EXISTS(SELECT 1 FROM messaging_snoozed_order p INDEXED BY messaging_snoozed_legacy
                WHERE {bounds} AND {LEGACY}{group_filters})"
        ),
        values.clone(),
        |row| row.get::<_, bool>(0),
    )?
    .unwrap_or(false);
    if legacy {
        return Ok(None);
    }
    let limit = i64::try_from(query.limit).unwrap_or(i64::MAX);
    let offset = i64::try_from(query.cursor.unwrap_or(0)).unwrap_or(i64::MAX);
    let source = if let Some((reasons, flags)) = groups {
        let index = match (query.thread_id.is_some(), query.sender.is_some()) {
            (true, true) => "thread_sender_flags",
            (true, false) => "thread_flags",
            (false, true) => "sender_flags",
            (false, false) => "flags",
        };
        values.push(Value::Integer(limit.saturating_add(offset)));
        let count = values.len();
        // Every row in the requested slice appears in its equality group's top offset + limit.
        format!(
            "SELECT json_extract(candidate.value, '$[0]') AS message_id,
                    json_extract(candidate.value, '$[1]') AS wire_seq,
                    json_extract(candidate.value, '$[2]') AS has_deadline,
                    json_extract(candidate.value, '$[3]') AS deadline_ms
               FROM json_each(?{reasons}) reasons CROSS JOIN json_each(?{flags}) flags
               CROSS JOIN json_each((
                   SELECT json_group_array(json_array(message_id, wire_seq, has_deadline, deadline_ms))
                     FROM (SELECT p.message_id, p.wire_seq, p.has_deadline, p.deadline_ms
                             FROM messaging_snoozed_order p INDEXED BY messaging_snoozed_by_{index}
                            WHERE {bounds} AND p.delivered_because IS reasons.value
                              AND p.attachment_flags = flags.value
                            ORDER BY {ORDER} LIMIT ?{count})
               )) candidate"
        )
    } else {
        format!(
            "SELECT p.message_id, p.wire_seq, p.has_deadline, p.deadline_ms
               FROM messaging_snoozed_order p INDEXED BY messaging_snoozed_by_deadline WHERE {bounds}"
        )
    };
    values.extend([Value::Integer(limit), Value::Integer(offset)]);
    Ok(Some((
        format!("WITH page AS MATERIALIZED ({source} ORDER BY {ORDER} LIMIT ? OFFSET ?)"),
        values,
    )))
}
