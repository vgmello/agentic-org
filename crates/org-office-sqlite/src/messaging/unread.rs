//! Selects unread delivery keys before inbox hydration.

use org_store::{EngineError, Id};
use rusqlite::{types::Value, Connection};

use super::super::organization::{all, one, text};
use super::CANONICAL_SNOOZE_MS;

const DEADLINE_SHIFTS: [i64; 16] = [0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56, 60];
const ORIGIN_INDEX: &str = "messaging_unread_deadlines_by_origin";
const SENDER_INDEX: &str = "messaging_unread_deadlines_by_sender";

pub(super) fn has_deadlines(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = ?1)",
        [ORIGIN_INDEX],
        |row| row.get(0),
    )
}

/// Canonical deadlines have one origin-ordered key per range level.
/// Untimed and legacy deliveries each use a single separate group.
pub(super) fn install_deadlines(db: &Connection) -> rusqlite::Result<()> {
    if has_deadlines(db)? {
        return Ok(());
    }
    let canonical_ms = CANONICAL_SNOOZE_MS.replace("snoozed_until", "m.expires_at");
    let levels = DEADLINE_SHIFTS.map(|shift| format!("({shift})")).join(", ");
    let select = format!(
        "SELECT d.organization_id, d.employee_id, d.message_id, d.origin_sequence,
                d.sender, d.is_urgent, levels.column1,
                CASE WHEN d.always_live THEN 0 WHEN d.due_ms IS NULL THEN 1
                     ELSE d.due_ms >> levels.column1 END
           FROM (SELECT s.organization_id, s.employee_id, s.message_id, s.origin_sequence,
                        coalesce(m.sender_employee_id, 'office') AS sender,
                        coalesce(m.kind = 'request' OR m.priority IN ('high', 'urgent'), 0) AS is_urgent,
                        (s.expired_waiting_person != 0 OR m.expires_at IS NULL) AS always_live,
                        CASE WHEN s.expired_waiting_person = 0 AND m.expires_at >= '1970-01-01T00:00:00'
                             THEN ({canonical_ms}) + min(coalesce(m.ttl_ms, 0) / 4, 2000) END AS due_ms
                   FROM message_recipient_states s JOIN messages m
                     ON m.organization_id = s.organization_id AND m.id = s.message_id
                  WHERE s.state = 'unread') d
           CROSS JOIN (VALUES (-1), {levels}) levels
          WHERE (d.due_ms IS NULL) = (levels.column1 = -1)"
    );
    let upsert = "INSERT OR REPLACE INTO messaging_unread_deadlines";
    let put_delivery = format!(
        "{upsert} {select} AND d.organization_id = new.organization_id
          AND d.employee_id = new.employee_id AND d.message_id = new.message_id;"
    );
    let put_message = format!(
        "{upsert} {select} AND d.organization_id = new.organization_id AND d.message_id = new.id;"
    );
    // These draft indexes are derived. Distinct names let the earlier writer
    // recreate its own projection on rollback while these triggers still run.
    db.execute_batch(&format!(
        "DROP TRIGGER IF EXISTS messaging_unread_expiry_delivery_insert;
         DROP TRIGGER IF EXISTS messaging_unread_expiry_delivery_update;
         DROP TRIGGER IF EXISTS messaging_unread_expiry_message_insert;
         DROP TRIGGER IF EXISTS messaging_unread_expiry_message_update;
         DROP TABLE IF EXISTS messaging_unread_expiry;
         CREATE TABLE messaging_unread_deadlines (
           organization_id TEXT NOT NULL, employee_id TEXT NOT NULL,
           message_id TEXT NOT NULL, origin_sequence INTEGER NOT NULL,
           sender TEXT NOT NULL, is_urgent INTEGER NOT NULL CHECK (is_urgent IN (0, 1)),
           shift INTEGER NOT NULL, bucket INTEGER NOT NULL,
           PRIMARY KEY (organization_id, employee_id, message_id, shift),
           FOREIGN KEY (organization_id, message_id, employee_id)
             REFERENCES message_recipient_states(organization_id, message_id, employee_id)
             ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED
         ) STRICT, WITHOUT ROWID;
         INSERT INTO messaging_unread_deadlines {select};
         CREATE INDEX {ORIGIN_INDEX} ON messaging_unread_deadlines
           (organization_id, employee_id, shift, bucket, is_urgent, origin_sequence, message_id);
         CREATE INDEX {SENDER_INDEX} ON messaging_unread_deadlines
           (organization_id, employee_id, shift, bucket, sender, is_urgent, origin_sequence, message_id);
         CREATE INDEX messaging_unread_deadlines_by_message
           ON messaging_unread_deadlines(organization_id, message_id);
         CREATE TRIGGER messaging_unread_deadlines_delivery_insert AFTER INSERT ON message_recipient_states
           WHEN new.state = 'unread' BEGIN {put_delivery} END;
         CREATE TRIGGER messaging_unread_deadlines_delivery_update
           AFTER UPDATE OF state, expired_waiting_person, origin_sequence,
                           organization_id, employee_id, message_id ON message_recipient_states
           WHEN (old.state, old.expired_waiting_person, old.origin_sequence,
                 old.organization_id, old.employee_id, old.message_id)
              IS NOT (new.state, new.expired_waiting_person, new.origin_sequence,
                      new.organization_id, new.employee_id, new.message_id)
           BEGIN
             DELETE FROM messaging_unread_deadlines WHERE organization_id = new.organization_id
               AND employee_id = new.employee_id AND message_id = new.message_id;
             {put_delivery}
           END;
         CREATE TRIGGER messaging_unread_deadlines_message_insert AFTER INSERT ON messages
           BEGIN {put_message} END;
         CREATE TRIGGER messaging_unread_deadlines_message_update
           AFTER UPDATE OF expires_at, ttl_ms, sender_employee_id, kind, priority ON messages
           WHEN (old.expires_at, old.ttl_ms, old.sender_employee_id, old.kind, old.priority)
              IS NOT (new.expires_at, new.ttl_ms, new.sender_employee_id, new.kind, new.priority)
           BEGIN
             DELETE FROM messaging_unread_deadlines
               WHERE organization_id = old.organization_id AND message_id = old.id;
             {put_message}
           END;"
    ))
}

fn blocks(now: Option<i64>, bounds: Option<(i64, i64)>, expired: bool) -> Vec<(i64, i64)> {
    // Shift -1 holds untimed deliveries (group 0) and legacy deadlines (group 1).
    let mut blocks = if expired {
        vec![(-1, 1)]
    } else {
        vec![(-1, 0)]
    };
    if !expired && now.is_some() {
        blocks.push((-1, 1));
    }
    let Some((first, last)) = bounds else {
        return blocks;
    };
    let cutoff = i128::from(now.unwrap_or(i64::MAX));
    let (mut first, mut last) = (i128::from(first), i128::from(last));
    if expired {
        last = last.min(cutoff);
    } else {
        first = first.max(cutoff + 1);
    }
    // A disjoint cover requires at most 15 partial blocks at either end of each level.
    while first <= last {
        let shift = DEADLINE_SHIFTS
            .into_iter()
            .rev()
            .find(|&shift| {
                let width = 1_i128 << shift;
                first % width == 0 && first + width - 1 <= last
            })
            .unwrap_or(0);
        let bucket = i64::try_from(first >> shift).expect("bucket fits the signed deadline range");
        blocks.push((shift, bucket));
        first += 1_i128 << shift;
    }
    blocks
}

fn keys(
    db: &Connection,
    mut args: Vec<Value>,
    blocks: Vec<(i64, i64)>,
    from: Option<&str>,
    urgent_only: bool,
    expired: bool,
) -> Result<Vec<(i64, String)>, EngineError> {
    let limit = if expired { 100 } else { 1 };
    args.extend([
        Value::Integer(i64::from(expired)),
        text(&serde_json::json!(blocks).to_string()),
        Value::Integer(limit),
    ]);
    let (index, sender_filter) = if let Some(from) = from {
        args.push(text(from));
        (SENDER_INDEX, " AND e.sender = ?7")
    } else {
        (ORIGIN_INDEX, "")
    };
    let urgency = if urgent_only {
        "(VALUES (1))"
    } else {
        "(VALUES (0), (1))"
    };
    let mut keys = all(
        db,
        &format!(
            "SELECT json_extract(candidate.value, '$[0]'), json_extract(candidate.value, '$[1]')
               FROM json_each(?5) bounds CROSS JOIN {urgency} urgency CROSS JOIN json_each((
                 SELECT json_group_array(json_array(origin_sequence, message_id)) FROM (
                   SELECT e.origin_sequence, e.message_id
                     FROM messaging_unread_deadlines e INDEXED BY {index}
                    WHERE e.organization_id = ?1 AND e.employee_id = ?2
                      AND e.shift = json_extract(bounds.value, '$[0]')
                      AND e.bucket = json_extract(bounds.value, '$[1]')
                      AND e.is_urgent = urgency.column1{sender_filter}
                      AND CASE WHEN e.shift = -1 AND e.bucket = 1 THEN coalesce((
                           SELECT ?3 >= rfc3339_ms(m.expires_at) + min(coalesce(m.ttl_ms, 0) / 4, 2000)
                             FROM messages m WHERE m.organization_id = e.organization_id AND m.id = e.message_id
                          ), 1) ELSE ?4 END = ?4
                    ORDER BY e.origin_sequence, e.message_id LIMIT ?6
                 )
               )) candidate"
        ),
        args,
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    keys.sort_unstable();
    keys.truncate(usize::try_from(limit).expect("unread result limit is positive"));
    Ok(keys)
}

pub(super) struct UnreadKeys {
    pub(super) current: Option<String>,
    pub(super) expired: Vec<String>,
}

pub(super) fn select(
    db: &Connection,
    scope: &str,
    employee: &Id,
    from: Option<&str>,
    urgent_only: bool,
    now_utc: &str,
) -> Result<UnreadKeys, EngineError> {
    let (now, first, last): (Option<i64>, Option<i64>, Option<i64>) = one(
        db,
        &format!(
            "SELECT rfc3339_ms(?3),
              (SELECT e.bucket FROM messaging_unread_deadlines e INDEXED BY {ORIGIN_INDEX}
                WHERE e.organization_id = ?1 AND e.employee_id = ?2 AND e.shift = 0
                ORDER BY e.bucket LIMIT 1),
              (SELECT e.bucket FROM messaging_unread_deadlines e INDEXED BY {ORIGIN_INDEX}
                WHERE e.organization_id = ?1 AND e.employee_id = ?2 AND e.shift = 0
                ORDER BY e.bucket DESC LIMIT 1)"
        ),
        vec![text(scope), text(employee.as_str()), text(now_utc)],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?
    .unwrap_or_default();
    let bounds = first.zip(last);
    let args = vec![
        text(scope),
        text(employee.as_str()),
        now.map_or(Value::Null, Value::Integer),
    ];
    let current = keys(
        db,
        args.clone(),
        blocks(now, bounds, false),
        from,
        urgent_only,
        false,
    )?
    .pop()
    .map(|(_, id)| id);
    let expired = keys(db, args, blocks(now, bounds, true), from, urgent_only, true)?
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    Ok(UnreadKeys { current, expired })
}
