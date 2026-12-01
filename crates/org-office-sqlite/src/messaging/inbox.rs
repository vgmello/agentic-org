//! Retrieves a recipient's inbox rows before decoding or loading their attachments.

use org_office::messaging::{
    ask_card::{is_ask_outcome, AskCard},
    ports::{compare_snooze_deadlines, InboxDelivery, InboxQuery, SnoozeWakeQuery, UnreadPeek},
    records::{delivered_because_str, lifecycle_str},
};
use org_proto::msg::MessageLifecycleState;
use org_store::{EngineError, Id};
use rusqlite::{functions::FunctionFlags, types::Value, Connection, Row};

use super::super::{
    failed,
    organization::{all, number, one, text, whole},
};
use super::files::attach_page_files;
use super::history::filter_attachments;
use super::rows::{message_row, recipient_state_at, MSG_SELECT, STATE_SELECT};
use super::{snoozed, unread, CANONICAL_SNOOZE_MS};

const FROM: &str = " FROM message_recipient_states s
    JOIN messages m ON m.organization_id = s.organization_id AND m.id = s.message_id
    LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id
    WHERE s.organization_id = ?1 AND s.employee_id = ?2";
const SEQUENCE: &str = "coalesce(lm.local_seq, m.origin_sequence)";
const MAX_RECENT_PREFIX: usize = 256;
const PAGE_DELIVERY_JOINS: &str = "CROSS JOIN message_recipient_states s
           ON s.organization_id = ?1 AND s.employee_id = ?2 AND s.message_id = page.message_id
         JOIN messages m ON m.organization_id = s.organization_id AND m.id = s.message_id
         LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id";
const SELECTED_ASK_IS_OPEN: &str = "NOT coalesce((
    SELECT CASE WHEN a.answer_json IS NOT NULL AND NOT json_valid(a.answer_json)
                THEN 1 ELSE valid_ask_outcome(a.answer_json) END
      FROM messaging_answers a
     WHERE a.organization_id = m.organization_id AND a.message_id = m.id
     ORDER BY CASE WHEN a.reason = 'origin-close' AND a.answer_json IS NOT NULL THEN 0 ELSE 1 END,
              coalesce(a.accepted_at, ''), a.employee_id LIMIT 1
), 0)";

/// A recipient-scoped index of the only historical state the active owner inbox can include.
/// A NULL status means a writer has changed the ask and the exact predicate must run again.
pub(super) fn install_read_request_deliveries(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE messaging_read_request_deliveries (
           organization_id TEXT NOT NULL,
           employee_id TEXT NOT NULL,
           message_id TEXT NOT NULL,
           is_open INTEGER CHECK (is_open IN (0, 1)),
           PRIMARY KEY (organization_id, employee_id, message_id),
           FOREIGN KEY (organization_id, message_id, employee_id)
             REFERENCES message_recipient_states(organization_id, message_id, employee_id)
             ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
         ) STRICT, WITHOUT ROWID;
         CREATE INDEX messaging_read_requests_by_message
           ON messaging_read_request_deliveries(organization_id, message_id);
         CREATE INDEX messaging_open_read_requests
           ON messaging_read_request_deliveries(organization_id, employee_id, message_id) WHERE is_open IS NOT 0;
         CREATE INDEX messaging_unclassified_read_requests
           ON messaging_read_request_deliveries(organization_id, message_id) WHERE is_open IS NULL;
         CREATE TABLE messaging_read_request_outcomes (
           organization_id TEXT NOT NULL,
           message_id TEXT NOT NULL,
           is_open INTEGER NOT NULL CHECK (is_open IN (0, 1)),
           PRIMARY KEY (organization_id, message_id),
           FOREIGN KEY (organization_id, message_id) REFERENCES messages(organization_id, id)
             ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
         ) STRICT, WITHOUT ROWID;
         CREATE TRIGGER messaging_classified_read_request AFTER INSERT ON messaging_read_request_outcomes
         BEGIN
           UPDATE messaging_read_request_deliveries SET is_open = new.is_open
            WHERE organization_id = new.organization_id AND message_id = new.message_id AND is_open IS NULL;
         END;
         INSERT INTO messaging_read_request_deliveries(organization_id, employee_id, message_id)
           SELECT s.organization_id, s.employee_id, s.message_id FROM message_recipient_states s
           JOIN messages m ON m.organization_id = s.organization_id AND m.id = s.message_id
           WHERE s.state = 'read' AND m.kind = 'request';",
    )?;
    let from_delivery =
        "INSERT INTO messaging_read_request_deliveries(organization_id, employee_id, message_id, is_open)
        SELECT new.organization_id, new.employee_id, new.message_id, outcome.is_open FROM messages m
          LEFT JOIN messaging_read_request_outcomes outcome
            ON outcome.organization_id = m.organization_id AND outcome.message_id = m.id
         WHERE m.organization_id = new.organization_id AND m.id = new.message_id
           AND m.kind = 'request' AND new.state = 'read';";
    let from_message = "INSERT OR IGNORE INTO messaging_read_request_deliveries(organization_id, employee_id, message_id)
        SELECT s.organization_id, s.employee_id, s.message_id FROM message_recipient_states s
         WHERE s.organization_id = new.organization_id AND s.message_id = new.id
           AND s.state = 'read' AND new.kind = 'request';";
    db.execute_batch(&format!(
        "CREATE TRIGGER messaging_read_request_insert AFTER INSERT ON message_recipient_states
           WHEN new.state = 'read' BEGIN {from_delivery} END;
         CREATE TRIGGER messaging_read_request_state AFTER UPDATE OF state ON message_recipient_states
           WHEN new.state IS NOT old.state AND (old.state = 'read' OR new.state = 'read')
           BEGIN
             DELETE FROM messaging_read_request_deliveries WHERE organization_id = old.organization_id
               AND message_id = old.message_id AND employee_id = old.employee_id AND old.state = 'read';
             {from_delivery}
           END;
         CREATE TRIGGER messaging_read_request_message_insert AFTER INSERT ON messages
           WHEN new.kind = 'request' BEGIN {from_message} END;
         CREATE TRIGGER messaging_read_request_message_kind AFTER UPDATE OF kind ON messages
           WHEN new.kind IS NOT old.kind AND (old.kind = 'request' OR new.kind = 'request')
           BEGIN
             DELETE FROM messaging_read_request_outcomes
               WHERE organization_id = old.organization_id AND message_id = old.id;
             DELETE FROM messaging_read_request_deliveries
               WHERE organization_id = old.organization_id AND message_id = old.id AND old.kind = 'request';
             {from_message}
           END;
         CREATE TRIGGER messaging_read_request_metadata AFTER UPDATE OF metadata_json ON messages
           WHEN new.kind = 'request' AND old.metadata_json IS NOT new.metadata_json
           BEGIN
             DELETE FROM messaging_read_request_outcomes WHERE organization_id = new.organization_id AND message_id = new.id;
             UPDATE messaging_read_request_deliveries SET is_open = NULL
               WHERE organization_id = new.organization_id AND message_id = new.id;
           END;"
    ))?;
    // These triggers also run after downgrade. No trigger references a Rust predicate.
    for (event, row) in [("INSERT", "new"), ("UPDATE", "new"), ("DELETE", "old")] {
        db.execute_batch(&format!(
            "CREATE TRIGGER messaging_read_request_answer_{event} AFTER {event} ON messaging_answers
             BEGIN
               DELETE FROM messaging_read_request_outcomes
                 WHERE organization_id = {row}.organization_id AND message_id = {row}.message_id;
               UPDATE messaging_read_request_deliveries SET is_open = NULL
                 WHERE organization_id = {row}.organization_id AND message_id = {row}.message_id;
             END;"
        ))?;
    }
    Ok(())
}

/// Keep the delivery predicates and wire order in one seekable index. A read
/// ask's status is absent for ordinary deliveries and -1 while unclassified.
pub(super) fn install_recipient_order(db: &Connection) -> rusqlite::Result<()> {
    let select =
        "SELECT s.organization_id, s.employee_id, s.message_id, s.state, s.delivered_because,
                         h.wire_seq, h.sender_employee_id, h.thread_id, h.has_image + 2 * h.has_file,
                         CASE WHEN r.message_id IS NOT NULL THEN coalesce(r.is_open, -1) END,
                         m.created_at, coalesce(m.kind = 'request' OR m.priority IN ('high', 'urgent'), 0),
                         s.triaged_at IS NULL
                    FROM message_recipient_states s
                    JOIN messaging_history_order h
                      ON h.organization_id = s.organization_id AND h.message_id = s.message_id
                    JOIN messages m ON m.organization_id = s.organization_id AND m.id = s.message_id
                    LEFT JOIN messaging_read_request_deliveries r
                      ON r.organization_id = s.organization_id AND r.employee_id = s.employee_id
                     AND r.message_id = s.message_id";
    db.execute_batch(&format!(
        "CREATE TABLE messaging_recipient_order (
           organization_id TEXT NOT NULL,
           employee_id TEXT NOT NULL,
           message_id TEXT NOT NULL,
           state TEXT NOT NULL,
           delivered_because TEXT,
           wire_seq INTEGER NOT NULL,
           sender_employee_id TEXT NOT NULL,
           thread_id TEXT NOT NULL,
           attachment_flags INTEGER NOT NULL CHECK (attachment_flags BETWEEN 0 AND 3),
           is_open INTEGER CHECK (is_open IN (-1, 0, 1)),
           notify_created_at TEXT NOT NULL,
           notify_urgent INTEGER NOT NULL CHECK (notify_urgent IN (0, 1)),
           notify_untriaged INTEGER NOT NULL CHECK (notify_untriaged IN (0, 1)),
           PRIMARY KEY (organization_id, employee_id, message_id),
           FOREIGN KEY (organization_id, message_id, employee_id)
             REFERENCES message_recipient_states(organization_id, message_id, employee_id)
             ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
           FOREIGN KEY (organization_id, message_id)
             REFERENCES messaging_history_order(organization_id, message_id)
             ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
         ) STRICT, WITHOUT ROWID;
         INSERT INTO messaging_recipient_order {select};
         CREATE INDEX messaging_recipient_order_by_message
           ON messaging_recipient_order(organization_id, message_id);
         CREATE INDEX messaging_recipient_wire
           ON messaging_recipient_order(organization_id, employee_id, wire_seq, message_id);
         CREATE INDEX messaging_recipient_state_wire
           ON messaging_recipient_order(organization_id, employee_id, state, wire_seq, message_id);
         CREATE INDEX messaging_recipient_thread_wire
           ON messaging_recipient_order(organization_id, employee_id, thread_id, wire_seq, message_id);
         CREATE INDEX messaging_recipient_sender_wire
           ON messaging_recipient_order(organization_id, employee_id, sender_employee_id, wire_seq, message_id);
         CREATE INDEX messaging_recipient_unread_sender_wire
           ON messaging_recipient_order(organization_id, employee_id, sender_employee_id, wire_seq, message_id)
           WHERE state = 'unread';
         CREATE INDEX messaging_recipient_reason_wire
           ON messaging_recipient_order(organization_id, employee_id, delivered_because, wire_seq, message_id);
         CREATE INDEX messaging_recipient_state_reason_wire
           ON messaging_recipient_order(organization_id, employee_id, state, delivered_because, wire_seq, message_id);
         CREATE INDEX messaging_recipient_attachment_filters_wire
           ON messaging_recipient_order(organization_id, employee_id, state, delivered_because,
                                        attachment_flags, wire_seq, message_id);
         CREATE INDEX messaging_recipient_sender_filters_wire
           ON messaging_recipient_order(organization_id, employee_id, sender_employee_id, state,
                                        delivered_because, attachment_flags, wire_seq, message_id);
         CREATE INDEX messaging_recipient_thread_filters_wire
           ON messaging_recipient_order(organization_id, employee_id, thread_id, state, delivered_because,
                                        attachment_flags, wire_seq, message_id);
         CREATE INDEX messaging_recipient_thread_sender_filters_wire
           ON messaging_recipient_order(organization_id, employee_id, thread_id, sender_employee_id, state,
                                        delivered_because, attachment_flags, wire_seq, message_id);
         CREATE INDEX messaging_recipient_notify_urgent
           ON messaging_recipient_order(organization_id, employee_id, message_id)
           WHERE state = 'unread' AND notify_urgent = 1;
         CREATE INDEX messaging_recipient_notify_sweep
           ON messaging_recipient_order(organization_id, employee_id, notify_created_at, message_id)
           WHERE state = 'unread' AND notify_urgent = 0 AND notify_untriaged = 1;
         CREATE INDEX messaging_recipient_read_ask_wire
           ON messaging_recipient_order(organization_id, employee_id, wire_seq, message_id)
           WHERE is_open IN (-1, 1);"
    ))?;
    let upsert = "ON CONFLICT (organization_id, employee_id, message_id) DO UPDATE SET
                    state = excluded.state, delivered_because = excluded.delivered_because,
                    wire_seq = excluded.wire_seq, sender_employee_id = excluded.sender_employee_id,
                    thread_id = excluded.thread_id, attachment_flags = excluded.attachment_flags,
                    is_open = excluded.is_open, notify_created_at = excluded.notify_created_at,
                    notify_urgent = excluded.notify_urgent, notify_untriaged = excluded.notify_untriaged";
    let from_delivery = format!(
        "INSERT INTO messaging_recipient_order {select}
          WHERE s.organization_id = new.organization_id AND s.employee_id = new.employee_id
            AND s.message_id = new.message_id {upsert};"
    );
    db.execute_batch(&format!(
        "CREATE TRIGGER messaging_recipient_order_delivery_insert AFTER INSERT ON message_recipient_states
           BEGIN {from_delivery} END;
         CREATE TRIGGER messaging_recipient_order_delivery_update
           AFTER UPDATE OF state, delivered_because, employee_id, triaged_at ON message_recipient_states
           WHEN new.state IS NOT old.state OR new.delivered_because IS NOT old.delivered_because
             OR new.employee_id IS NOT old.employee_id OR (new.triaged_at IS NULL) IS NOT (old.triaged_at IS NULL)
           BEGIN {from_delivery} END;
         CREATE TRIGGER messaging_recipient_order_message_update
           AFTER UPDATE OF kind, priority, created_at ON messages
           WHEN (new.kind, new.priority, new.created_at) IS NOT (old.kind, old.priority, old.created_at)
           BEGIN
             UPDATE messaging_recipient_order SET notify_created_at = new.created_at,
               notify_urgent = coalesce(new.kind = 'request' OR new.priority IN ('high', 'urgent'), 0)
              WHERE organization_id = new.organization_id AND message_id = new.id;
           END;
         CREATE TRIGGER messaging_recipient_order_history_insert AFTER INSERT ON messaging_history_order
           BEGIN
             INSERT INTO messaging_recipient_order {select}
              WHERE s.organization_id = new.organization_id AND s.message_id = new.message_id {upsert};
           END;
         CREATE TRIGGER messaging_recipient_order_history_update
           AFTER UPDATE OF wire_seq, sender_employee_id, thread_id, has_image, has_file ON messaging_history_order
           WHEN new.wire_seq IS NOT old.wire_seq OR new.sender_employee_id IS NOT old.sender_employee_id
             OR new.thread_id IS NOT old.thread_id OR new.has_image IS NOT old.has_image
             OR new.has_file IS NOT old.has_file
           BEGIN
             UPDATE messaging_recipient_order SET wire_seq = new.wire_seq,
               sender_employee_id = new.sender_employee_id, thread_id = new.thread_id,
               attachment_flags = new.has_image + 2 * new.has_file
              WHERE organization_id = new.organization_id AND message_id = new.message_id;
           END;"
    ))?;
    for (event_name, event, record, status) in [
        ("insert", "INSERT", "new", "coalesce(new.is_open, -1)"),
        (
            "update",
            "UPDATE OF is_open",
            "new",
            "coalesce(new.is_open, -1)",
        ),
        ("delete", "DELETE", "old", "NULL"),
    ] {
        db.execute_batch(&format!(
            "CREATE TRIGGER messaging_recipient_order_ask_{event_name}
               AFTER {event} ON messaging_read_request_deliveries
             BEGIN
               UPDATE messaging_recipient_order SET is_open = {status}
                WHERE organization_id = {record}.organization_id AND employee_id = {record}.employee_id
                  AND message_id = {record}.message_id AND is_open IS NOT {status};
             END;"
        ))?;
    }
    Ok(())
}

pub(super) fn has_recipient_scopes(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT count(*) = 2 FROM sqlite_schema
          WHERE name IN ('messaging_recipient_thread_wire', 'messaging_recipient_notify_sweep')",
        [],
        |row| row.get(0),
    )
}

pub(super) fn ensure_recipient_scopes(db: &Connection) -> rusqlite::Result<()> {
    if has_recipient_scopes(db)? {
        return Ok(());
    }
    // Rebuild only the derived delivery index. History owns the saved wire keys.
    db.execute_batch(
        "DROP TRIGGER IF EXISTS messaging_recipient_order_delivery_insert;
         DROP TRIGGER IF EXISTS messaging_recipient_order_delivery_update;
         DROP TRIGGER IF EXISTS messaging_recipient_order_message_update;
         DROP TRIGGER IF EXISTS messaging_recipient_order_history_insert;
         DROP TRIGGER IF EXISTS messaging_recipient_order_history_update;
         DROP TRIGGER IF EXISTS messaging_recipient_order_ask_insert;
         DROP TRIGGER IF EXISTS messaging_recipient_order_ask_update;
         DROP TRIGGER IF EXISTS messaging_recipient_order_ask_delete;
         DROP TABLE IF EXISTS messaging_recipient_order;",
    )?;
    install_recipient_order(db)
}

pub(crate) fn classify_read_requests(db: &Connection) -> rusqlite::Result<()> {
    // An ask's classification is independent of recipient-state snapshot replacement.
    // Only keys invalidated by an ask or answer change need to be classified again.
    db.prepare_cached(&format!(
        "INSERT INTO messaging_read_request_outcomes(organization_id, message_id, is_open)
         SELECT m.organization_id, m.id,
                CASE WHEN valid_ask_card(m.metadata_json -> '$.card') THEN {SELECTED_ASK_IS_OPEN} ELSE 0 END
           FROM (SELECT DISTINCT organization_id, message_id
                   FROM messaging_read_request_deliveries INDEXED BY messaging_unclassified_read_requests
                  WHERE is_open IS NULL) pending
           CROSS JOIN messages m ON m.organization_id = pending.organization_id AND m.id = pending.message_id
          WHERE m.kind = 'request'"
    ))?
    .execute([])?;
    Ok(())
}

pub(super) fn register_inbox_predicates(db: &Connection) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_DIRECTONLY;
    db.create_scalar_function("valid_ask_card", 1, flags, |ctx| {
        Ok(ctx
            .get_raw(0)
            .as_str()
            .ok()
            .is_some_and(|value| serde_json::from_str::<AskCard>(value).is_ok()))
    })?;
    db.create_scalar_function("valid_ask_outcome", 1, flags, |ctx| {
        let json: Option<String> = ctx.get(0)?;
        Ok(json.as_deref().is_some_and(is_ask_outcome))
    })?;
    db.create_scalar_function("mailbox_snooze_will_wake", 4, flags, |ctx| {
        let deadline: Option<String> = ctx.get(0)?;
        let task_marker: bool = ctx.get(1)?;
        let now_ms: Option<i64> = ctx.get(3)?;
        let query = SnoozeWakeQuery {
            after_task: ctx.get(2)?,
            now_ms: now_ms.and_then(|value| u64::try_from(value).ok()),
        };
        Ok(query.reason(deadline.as_deref(), task_marker).is_some())
    })
}

fn delivery_select() -> String {
    let states = STATE_SELECT
        .split(',')
        .map(|col| format!("s.{}", col.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("SELECT {MSG_SELECT}, {SEQUENCE}, {states}")
}

fn delivery_row(row: &Row<'_>) -> rusqlite::Result<InboxDelivery> {
    Ok(InboxDelivery {
        message: message_row(row)?,
        local_seq: number(row, 25)?,
        delivery: recipient_state_at(row, 26)?,
    })
}

pub(super) fn install_notification_indexes(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS messaging_snooze_due_time
           ON message_recipient_states(organization_id, employee_id, ({CANONICAL_SNOOZE_MS}))
           WHERE state = 'snoozed' AND snoozed_until IS NOT NULL;
         CREATE INDEX IF NOT EXISTS messaging_snooze_after_task
           ON message_recipient_states(organization_id, employee_id, message_id)
           WHERE state = 'snoozed' AND snooze_after_task = 1;"
    ))
}

pub(super) fn visit_notification_deliveries(
    db: &Connection,
    scope: &str,
    employee: &Id,
    snoozes: SnoozeWakeQuery,
    urgent_only: bool,
    sweep_before_utc: &str,
    visit: &mut dyn FnMut(InboxDelivery),
) -> Result<(), EngineError> {
    let now_ms = snoozes.now_ms.map(whole).transpose()?;
    let mut values = vec![
        text(scope),
        text(employee.as_str()),
        Value::Integer(i64::from(snoozes.after_task)),
        now_ms.unwrap_or(Value::Null),
    ];
    // These explicitly indexed ranges do not need STAT4 to specialize on the
    // bound strings. A text expression keeps rebinding from recompiling the
    // entire compound statement while preserving the index constraints.
    // The after-task hot path already includes all unread deliveries.
    let unread_states = if snoozes.after_task && !urgent_only {
        format!(
            "SELECT {STATE_SELECT} FROM message_recipient_states INDEXED BY message_recipient_unread_claim
               WHERE organization_id = (?1 || '') AND employee_id = (?2 || '') AND state = 'unread'"
        )
    } else {
        values.extend([
            Value::Integer(i64::from(urgent_only)),
            text(sweep_before_utc),
        ]);
        format!(
            "SELECT {STATE_SELECT} FROM (
                 SELECT message_id AS candidate_id FROM messaging_recipient_order
                   INDEXED BY messaging_recipient_notify_urgent
                   WHERE organization_id = (?1 || '') AND employee_id = (?2 || '')
                     AND state = 'unread' AND notify_urgent = 1
                 UNION ALL
                 SELECT message_id FROM messaging_recipient_order INDEXED BY messaging_recipient_notify_sweep
                   WHERE organization_id = (?1 || '') AND employee_id = (?2 || '') AND state = 'unread'
                     AND notify_urgent = 0 AND notify_untriaged = 1
                     AND NOT ?5 AND notify_created_at COLLATE BINARY < (?6 || '')
             ) unread_keys CROSS JOIN message_recipient_states candidate
                ON candidate.organization_id = (?1 || '') AND candidate.employee_id = (?2 || '')
                  AND candidate.message_id = unread_keys.candidate_id"
        )
    };
    let mut query = || -> rusqlite::Result<()> {
        let sql = format!(
            "WITH eligible AS (
                 {unread_states}
                 UNION ALL
                 SELECT {STATE_SELECT} FROM message_recipient_states INDEXED BY messaging_snooze_after_task
                   WHERE organization_id = (?1 || '') AND employee_id = (?2 || '') AND state = 'snoozed'
                     AND snooze_after_task = 1 AND ?3 = 1
                 UNION ALL
                 SELECT {STATE_SELECT} FROM (
                   SELECT message_id AS candidate_id
                   FROM messaging_snoozed_order INDEXED BY messaging_snoozed_by_deadline
                   WHERE organization_id = (?1 || '') AND employee_id = (?2 || '') AND has_deadline = 1
                     AND deadline_ms <= coalesce(?4, 9223372036854775807)
                 ) due CROSS JOIN message_recipient_states candidate
                   ON candidate.organization_id = (?1 || '') AND candidate.employee_id = (?2 || '')
                     AND candidate.message_id = due.candidate_id
                 WHERE NOT ?3 OR candidate.snooze_after_task = 0
                 UNION ALL
                 SELECT {STATE_SELECT} FROM (
                   SELECT message_id AS candidate_id, pending AS deadline_pending
                   FROM messaging_snoozed_order INDEXED BY messaging_snoozed_legacy
                   WHERE organization_id = (?1 || '') AND employee_id = (?2 || '') AND {legacy}
                 ) due CROSS JOIN message_recipient_states candidate
                   ON candidate.organization_id = (?1 || '') AND candidate.employee_id = (?2 || '')
                     AND candidate.message_id = due.candidate_id
                 WHERE (NOT ?3 OR candidate.snooze_after_task = 0)
                   AND (due.deadline_pending = 0 OR
                       mailbox_snooze_will_wake(snoozed_until, snooze_after_task, ?3, ?4))
             ) {} FROM eligible s
             CROSS JOIN messages m ON m.organization_id = s.organization_id AND m.id = s.message_id
             LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id",
            delivery_select(),
            legacy = snoozed::LEGACY,
        );
        let mut statement = db.prepare_cached(&sql)?;
        for row in statement.query_map(rusqlite::params_from_iter(values.iter()), delivery_row)? {
            visit(row?);
        }
        Ok(())
    };
    query().map_err(|error| failed(db, "reading notification candidates", &error))
}

pub(super) fn claimable(
    db: &Connection,
    scope: &str,
    employee: &Id,
    message_id: Option<&str>,
) -> Result<Option<InboxDelivery>, EngineError> {
    let mut args = vec![text(scope), text(employee.as_str())];
    let tail = if let Some(id) = message_id {
        args.push(text(id));
        " AND s.message_id = ?3"
    } else {
        " AND s.state = 'unread' ORDER BY s.origin_sequence, s.message_id LIMIT 1"
    };
    one(
        db,
        &format!("{}{FROM}{tail}", delivery_select()),
        args,
        delivery_row,
    )
}

pub(super) fn owner_page(
    db: &Connection,
    scope: &str,
    owner: &Id,
    limit: usize,
) -> Result<Vec<InboxDelivery>, EngineError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let args = vec![
        text(scope),
        text(owner.as_str()),
        Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)),
    ];
    let mut rows = owner_page_from_recent(db, &args, limit)?;
    if rows.len() < limit {
        // Seek each disjoint candidate branch in wire order and merge at most
        // two pages of keys. Only unclassified read asks need live validation.
        let unread = owner_eligibility("1");
        let read = owner_eligibility("0");
        rows = all(
            db,
            &format!(
                "WITH unread AS (
                    SELECT candidates.message_id, candidates.wire_seq
                      FROM messaging_recipient_order candidates INDEXED BY messaging_recipient_state_wire
                      CROSS JOIN messages m ON m.organization_id = candidates.organization_id AND m.id = candidates.message_id
                     WHERE candidates.organization_id = ?1 AND candidates.employee_id = ?2
                       AND candidates.state = 'unread' AND {unread}
                     ORDER BY candidates.wire_seq DESC, candidates.message_id DESC LIMIT ?3
                 ), read_asks AS (
                    SELECT candidates.message_id, candidates.wire_seq
                      FROM messaging_recipient_order candidates INDEXED BY messaging_recipient_read_ask_wire
                      CROSS JOIN messages m ON m.organization_id = candidates.organization_id AND m.id = candidates.message_id
                     WHERE candidates.organization_id = ?1 AND candidates.employee_id = ?2
                       AND candidates.is_open IN (-1, 1) AND {read}
                     ORDER BY candidates.wire_seq DESC, candidates.message_id DESC LIMIT ?3
                 ), page AS MATERIALIZED (
                    SELECT * FROM unread UNION ALL SELECT * FROM read_asks
                    ORDER BY wire_seq DESC, message_id DESC LIMIT ?3
                 )
                 {} FROM page {PAGE_DELIVERY_JOINS}
                 ORDER BY page.wire_seq DESC, page.message_id DESC",
                delivery_select()
            ),
            args,
            delivery_row,
        )?;
    }
    attach_page_files(db, scope, rows.iter_mut().map(|row| &mut row.message))?;
    Ok(rows)
}

fn owner_eligibility(unread: &str) -> String {
    format!(
        "CASE WHEN candidates.is_open = 1 THEN 1
              WHEN valid_ask_card(m.metadata_json -> '$.card')
              THEN m.kind = 'request' AND {SELECTED_ASK_IS_OPEN}
              ELSE {unread} END"
    )
}

fn owner_page_from_recent(
    db: &Connection,
    args: &[Value],
    limit: usize,
) -> Result<Vec<InboxDelivery>, EngineError> {
    if limit > MAX_RECENT_PREFIX {
        return Ok(Vec::new());
    }
    // Every row beyond this prefix sorts after its last row. Use it only when it
    // supplies the whole page, including the authoritative lifecycle and ask check.
    let mut args = args.to_vec();
    let prefix = recent_prefix(&mut args, limit, None);
    let eligibility = owner_eligibility("s.state = 'unread'");
    let sql = format!(
        "{prefix}
         {} FROM recent AS page {PAGE_DELIVERY_JOINS}
         LEFT JOIN messaging_read_request_deliveries candidates
           ON candidates.organization_id = s.organization_id
          AND candidates.employee_id = s.employee_id AND candidates.message_id = s.message_id
          AND s.state = 'read'
         WHERE (s.state = 'unread' OR (candidates.message_id IS NOT NULL AND candidates.is_open IS NOT 0))
           AND {eligibility}
         ORDER BY page.wire_seq DESC, page.message_id DESC LIMIT ?3",
        delivery_select(),
    );
    all(db, &sql, args, delivery_row)
}

fn recent_prefix(args: &mut Vec<Value>, limit: usize, cursor: Option<u64>) -> String {
    let mut predicate = "organization_id = ?1".to_owned();
    if let Some(before) = cursor.and_then(|seq| i64::try_from(seq).ok()) {
        args.push(Value::Integer(before));
        predicate.push_str(&format!(" AND wire_seq < ?{}", args.len()));
    }
    args.push(Value::Integer(
        (limit * 8).clamp(64, MAX_RECENT_PREFIX) as i64
    ));
    format!(
        "WITH recent AS MATERIALIZED (
           SELECT message_id, wire_seq FROM messaging_history_order
             INDEXED BY messaging_history_by_wire_sequence
            WHERE {predicate} ORDER BY wire_seq DESC, message_id DESC LIMIT ?{}
         )",
        args.len(),
    )
}

pub(super) fn peek(
    db: &Connection,
    scope: &str,
    employee: &Id,
    from: Option<&str>,
    urgent_only: bool,
    now_utc: &str,
) -> Result<UnreadPeek, EngineError> {
    let keys = unread::select(db, scope, employee, from, urgent_only, now_utc)?;
    let current = match keys.current {
        Some(id) => one(
            db,
            &format!("{}{FROM} AND s.message_id = ?3", delivery_select()),
            vec![text(scope), text(employee.as_str()), text(&id)],
            delivery_row,
        )?,
        None => None,
    };
    Ok(UnreadPeek {
        current,
        expired_ids: keys.expired,
    })
}

fn append_filters(sql: &mut String, values: &mut Vec<Value>, query: InboxQuery<'_>) {
    if let Some(state) = query.state {
        sql.push_str(" AND s.state = ?");
        values.push(text(lifecycle_str(state)));
    }
    if let Some(because) = query.because {
        sql.push_str(" AND s.delivered_because = ?");
        values.push(text(delivered_because_str(because)));
    }
    if let Some(sender) = query.sender {
        sql.push_str(" AND m.sender_employee_id = ?");
        values.push(text(sender.as_str()));
    }
    if let Some(thread) = query.thread_id {
        sql.push_str(" AND (m.thread_root_id = ? OR (m.thread_root_id IS NULL AND m.id = ?))");
        values.extend([text(thread), text(thread)]);
    }
    filter_attachments(sql, query.attachments);
}

fn thread_page(
    db: &Connection,
    scope: &str,
    employee: &Id,
    thread: &str,
    query: InboxQuery<'_>,
) -> Result<Vec<InboxDelivery>, EngineError> {
    let mut sql = format!(
        "{} FROM messaging_recipient_order AS page INDEXED BY messaging_recipient_thread_wire
         {PAGE_DELIVERY_JOINS}
         WHERE page.organization_id = ?1 AND page.employee_id = ?2 AND page.thread_id = ?3",
        delivery_select(),
    );
    let mut values = vec![text(scope), text(employee.as_str()), text(thread)];
    if let Some(before) = query.cursor.and_then(|cursor| i64::try_from(cursor).ok()) {
        sql.push_str(" AND page.wire_seq < ?");
        values.push(Value::Integer(before));
    }
    append_filters(&mut sql, &mut values, query);
    sql.push_str(" ORDER BY page.wire_seq DESC, page.message_id DESC LIMIT ?");
    values.push(Value::Integer(
        i64::try_from(query.limit).unwrap_or(i64::MAX),
    ));
    let mut rows = all(db, &sql, values, delivery_row)?;
    attach_page_files(db, scope, rows.iter_mut().map(|row| &mut row.message))?;
    Ok(rows)
}

pub(super) fn page(
    db: &Connection,
    scope: &str,
    employee_id: &Id,
    query: InboxQuery<'_>,
) -> Result<Vec<InboxDelivery>, EngineError> {
    if query.limit == 0 {
        return Ok(Vec::new());
    }
    if query.state == Some(MessageLifecycleState::Snoozed) {
        return snoozed_page(db, scope, employee_id, query);
    }
    if let Some(thread) = query.thread_id {
        if query.state.is_some()
            || query.because.is_some()
            || query.sender.is_some()
            || query.attachments.has_image.is_some()
            || query.attachments.has_file.is_some()
        {
            return filtered_wire_page(db, scope, employee_id, query);
        }
        return thread_page(db, scope, employee_id, thread, query);
    }
    if query.limit <= MAX_RECENT_PREFIX {
        let mut values = vec![text(scope), text(employee_id.as_str())];
        let prefix = recent_prefix(&mut values, query.limit, query.cursor);
        let mut sql = format!(
            "{prefix} {} FROM recent AS page {PAGE_DELIVERY_JOINS} WHERE 1",
            delivery_select(),
        );
        // The numeric cursor already bounds the ordered prefix, before its LIMIT.
        append_filters(&mut sql, &mut values, query);
        sql.push_str(" ORDER BY page.wire_seq DESC, page.message_id DESC LIMIT ?");
        values.push(Value::Integer(
            i64::try_from(query.limit).unwrap_or(i64::MAX),
        ));
        let mut rows = all(db, &sql, values, delivery_row)?;
        if rows.len() == query.limit {
            attach_page_files(db, scope, rows.iter_mut().map(|row| &mut row.message))?;
            return Ok(rows);
        }
    }
    recipient_page(db, scope, employee_id, query)
}

fn recipient_page(
    db: &Connection,
    scope: &str,
    employee_id: &Id,
    query: InboxQuery<'_>,
) -> Result<Vec<InboxDelivery>, EngineError> {
    if query.sender.is_some() || !query.attachments.is_none() {
        return filtered_wire_page(db, scope, employee_id, query);
    }
    let index = match (query.state.is_some(), query.because.is_some()) {
        (false, false) => "messaging_recipient_wire",
        (true, false) => "messaging_recipient_state_wire",
        (false, true) => "messaging_recipient_reason_wire",
        (true, true) => "messaging_recipient_state_reason_wire",
    };
    let mut tail = format!(
        " FROM messaging_recipient_order s INDEXED BY {index}
          WHERE s.organization_id = ?1 AND s.employee_id = ?2"
    );
    let mut values = vec![text(scope), text(employee_id.as_str())];
    append_filters(&mut tail, &mut values, query);
    if let Some(before) = query.cursor.and_then(|cursor| i64::try_from(cursor).ok()) {
        tail.push_str(" AND s.wire_seq < ?");
        values.push(Value::Integer(before));
    }
    values.push(Value::Integer(
        i64::try_from(query.limit).unwrap_or(i64::MAX),
    ));
    let mut result = all(
        db,
        &format!(
            "WITH page AS MATERIALIZED (
               SELECT s.message_id, s.wire_seq {tail}
               ORDER BY s.wire_seq DESC, s.message_id DESC LIMIT ?
             )
             {} FROM page {PAGE_DELIVERY_JOINS}
             ORDER BY page.wire_seq DESC, page.message_id DESC",
            delivery_select(),
        ),
        values,
        delivery_row,
    )?;
    attach_page_files(db, scope, result.iter_mut().map(|row| &mut row.message))?;
    Ok(result)
}

fn snoozed_page(
    db: &Connection,
    scope: &str,
    employee_id: &Id,
    query: InboxQuery<'_>,
) -> Result<Vec<InboxDelivery>, EngineError> {
    let mut result = if let Some((keys, values)) =
        snoozed::page_keys(db, scope, employee_id, query)?
    {
        all(
            db,
            &format!(
                "{keys} {} FROM page {PAGE_DELIVERY_JOINS}
                 ORDER BY page.has_deadline DESC, page.deadline_ms, page.wire_seq DESC, page.message_id DESC",
                delivery_select(),
            ),
            values,
            delivery_row,
        )?
    } else {
        let mut tail = FROM.to_owned();
        let mut values = vec![text(scope), text(employee_id.as_str())];
        append_filters(&mut tail, &mut values, query);
        snoozed_page_by_legacy_order(
            db,
            scope,
            employee_id,
            &tail,
            values,
            query.cursor.unwrap_or(0),
            query.limit,
        )?
    };
    attach_page_files(db, scope, result.iter_mut().map(|row| &mut row.message))?;
    Ok(result)
}

fn filtered_wire_page(
    db: &Connection,
    scope: &str,
    employee_id: &Id,
    query: InboxQuery<'_>,
) -> Result<Vec<InboxDelivery>, EngineError> {
    let (page, values) = filtered_wire_page_keys(
        scope,
        employee_id,
        query,
        query.sender.map(Id::as_str),
        true,
    );
    let mut result = all(
        db,
        &format!(
            "{page} {} FROM page {PAGE_DELIVERY_JOINS}
             ORDER BY page.wire_seq DESC, page.message_id DESC",
            delivery_select(),
        ),
        values,
        delivery_row,
    )?;
    attach_page_files(db, scope, result.iter_mut().map(|row| &mut row.message))?;
    Ok(result)
}

pub(super) fn filtered_wire_page_keys(
    scope: &str,
    employee_id: &Id,
    query: InboxQuery<'_>,
    sender: Option<&str>,
    include_snoozed: bool,
) -> (String, Vec<Value>) {
    // These are the finite delivery states and reasons allowed by the storage contract.
    let states: Vec<_> = [
        "unread",
        "snoozed",
        "read",
        "done",
        "expired",
        "dead_letter",
    ]
    .into_iter()
    .filter(|&state| include_snoozed || state != "snoozed")
    .filter(|&state| query.state.is_none_or(|want| state == lifecycle_str(want)))
    .collect();
    let reasons = match query.because {
        Some(reason) => serde_json::json!([delivered_because_str(reason)]),
        None => serde_json::json!([
            null,
            "addressed",
            "mention",
            "thread_reply",
            "answer_candidate"
        ]),
    };
    let has_image = query.attachments.has_image;
    let has_file = query.attachments.has_file;
    let flags: Vec<_> = (0..4)
        .filter(|&flags| {
            has_image.is_none_or(|required| required == (flags & 1 != 0))
                && has_file.is_none_or(|required| required == (flags & 2 != 0))
        })
        .collect();
    let mut values = vec![
        text(scope),
        text(employee_id.as_str()),
        Value::Text(serde_json::json!(states).to_string()),
        Value::Text(reasons.to_string()),
        Value::Text(serde_json::json!(flags).to_string()),
        Value::Integer(i64::try_from(query.limit).unwrap_or(i64::MAX)),
    ];
    let index = match (query.thread_id.is_some(), sender.is_some()) {
        (true, true) => "messaging_recipient_thread_sender_filters_wire",
        (true, false) => "messaging_recipient_thread_filters_wire",
        (false, true) => "messaging_recipient_sender_filters_wire",
        (false, false) => "messaging_recipient_attachment_filters_wire",
    };
    let sender = if let Some(sender) = sender {
        values.push(text(sender));
        "AND s.sender_employee_id = ?7"
    } else {
        ""
    };
    let thread = if let Some(thread) = query.thread_id {
        values.push(text(thread));
        format!("AND s.thread_id = ?{}", values.len())
    } else {
        String::new()
    };
    let before = if let Some(before) = query.cursor.and_then(|cursor| i64::try_from(cursor).ok()) {
        values.push(Value::Integer(before));
        format!("AND s.wire_seq < ?{}", values.len())
    } else {
        String::new()
    };
    // Seek once per equality group before sorting the bounded set of candidate keys.
    let page = format!(
        "WITH page AS MATERIALIZED (
               SELECT json_extract(candidate.value, '$[0]') AS message_id,
                      json_extract(candidate.value, '$[1]') AS wire_seq
                 FROM json_each(?3) states CROSS JOIN json_each(?4) reasons CROSS JOIN json_each(?5) flags
                 CROSS JOIN json_each((
                   SELECT json_group_array(json_array(message_id, wire_seq))
                     FROM (SELECT s.message_id, s.wire_seq
                             FROM messaging_recipient_order s INDEXED BY {index}
                            WHERE s.organization_id = ?1 AND s.employee_id = ?2
                              AND s.state = states.value AND s.delivered_because IS reasons.value
                              AND s.attachment_flags = flags.value {sender} {thread} {before}
                            ORDER BY s.wire_seq DESC, s.message_id DESC LIMIT ?6)
                 )) candidate
                ORDER BY wire_seq DESC, message_id DESC LIMIT ?6
             )"
    );
    (page, values)
}

fn snoozed_page_by_legacy_order(
    db: &Connection,
    scope: &str,
    employee_id: &Id,
    tail: &str,
    values: Vec<Value>,
    offset: u64,
    limit: usize,
) -> Result<Vec<InboxDelivery>, EngineError> {
    // The fall-back comparison can mix parsed instants and raw text. Sort only keys before
    // fetching the selected bodies and attachments.
    let mut positions = all(
        db,
        &format!("SELECT m.id, {SEQUENCE}, s.snoozed_until{tail} ORDER BY s.message_id"),
        values,
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                number(row, 1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    positions.sort_by(|a, b| {
        compare_snooze_deadlines(a.2.as_deref(), b.2.as_deref())
            .then_with(|| (b.1, &b.0).cmp(&(a.1, &a.0)))
    });
    let ids: Vec<_> = positions
        .iter()
        .skip(usize::try_from(offset).unwrap_or(usize::MAX))
        .take(limit)
        .map(|position| &position.0)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids = serde_json::to_string(&ids).expect("message IDs serialize");
    all(
        db,
        &format!(
            "{}{FROM} AND s.message_id IN (SELECT value FROM json_each(?3))
            ORDER BY (SELECT key FROM json_each(?3) WHERE value = s.message_id)",
            delivery_select()
        ),
        vec![text(scope), text(employee_id.as_str()), text(&ids)],
        delivery_row,
    )
}
