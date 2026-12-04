//! Selects unread delivery keys before inbox hydration.

use org_store::{EngineError, Id};
use rusqlite::{types::Value, Connection};

use super::super::organization::{all, one, text};
use super::CANONICAL_SNOOZE_MS;

const DEADLINE_SHIFTS: [i64; 16] = [0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56, 60];
const ORIGIN_INDEX: &str = "messaging_unread_deadlines_by_origin";
const SENDER_INDEX: &str = "messaging_unread_deadlines_by_sender";

/// Canonical deadlines have one origin-ordered key per range level.
/// Untimed and legacy deliveries each use a single separate group.
pub(super) fn install_deadlines(db: &Connection) -> rusqlite::Result<()> {
    let canonical_ms = CANONICAL_SNOOZE_MS.replace("snoozed_until", "m.expires_at");
    let levels = DEADLINE_SHIFTS.map(|shift| format!("({shift})")).join(", ");
    let select = format!(
        "SELECT d.organization_id, d.employee_id, d.message_id, d.origin_sequence,
                d.sender, d.is_urgent, d.is_announcement, levels.column1,
                CASE WHEN d.always_live THEN 0 WHEN d.due_ms IS NULL THEN 1
                     ELSE d.due_ms >> levels.column1 END
           FROM (SELECT s.organization_id, s.employee_id, s.message_id, s.origin_sequence,
                        coalesce(m.sender_employee_id, 'office') AS sender,
                        coalesce(m.kind = 'request' OR m.priority IN ('high', 'urgent'), 0) AS is_urgent,
                        (s.delivered_because IS 'announcement') AS is_announcement,
                        (s.expired_waiting_person != 0 OR m.expires_at IS NULL) AS always_live,
                        CASE WHEN s.expired_waiting_person = 0 AND m.expires_at >= '1970-01-01T00:00:00'
                             THEN ({canonical_ms}) + min(coalesce(m.ttl_ms, 0) / 4, 2000) END AS due_ms
                   FROM message_recipient_states s JOIN messages m
                     ON m.organization_id = s.organization_id AND m.id = s.message_id
                  WHERE s.state = 'unread'
                    AND (s.delivered_because IS NOT 'announcement' OR m.priority = 'urgent')) d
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
    db.execute_batch(&format!(
        "CREATE TABLE messaging_unread_deadlines (
           organization_id TEXT NOT NULL, employee_id TEXT NOT NULL,
           message_id TEXT NOT NULL, origin_sequence INTEGER NOT NULL,
           sender TEXT NOT NULL, is_urgent INTEGER NOT NULL CHECK (is_urgent IN (0, 1)),
           is_announcement INTEGER NOT NULL CHECK (is_announcement IN (0, 1)),
           shift INTEGER NOT NULL, bucket INTEGER NOT NULL,
           PRIMARY KEY (organization_id, employee_id, message_id, shift),
           FOREIGN KEY (organization_id, message_id, employee_id)
             REFERENCES message_recipient_states(organization_id, message_id, employee_id)
             ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED
         ) STRICT, WITHOUT ROWID;
         CREATE INDEX {ORIGIN_INDEX} ON messaging_unread_deadlines
           (organization_id, employee_id, shift, bucket, is_urgent, origin_sequence, message_id);
         CREATE INDEX {SENDER_INDEX} ON messaging_unread_deadlines
           (organization_id, employee_id, shift, bucket, sender, is_urgent, origin_sequence, message_id);
         CREATE INDEX messaging_unread_deadlines_by_message
           ON messaging_unread_deadlines(organization_id, message_id);
         CREATE TRIGGER messaging_unread_deadlines_delivery_insert AFTER INSERT ON message_recipient_states
           WHEN new.state = 'unread' BEGIN {put_delivery} END;
         CREATE TRIGGER messaging_unread_deadlines_delivery_update
           AFTER UPDATE OF state, delivered_because, expired_waiting_person, origin_sequence,
                           organization_id, employee_id, message_id ON message_recipient_states
           WHEN (old.state, old.delivered_because, old.expired_waiting_person, old.origin_sequence,
                 old.organization_id, old.employee_id, old.message_id)
              IS NOT (new.state, new.delivered_because, new.expired_waiting_person, new.origin_sequence,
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

pub(super) struct UnreadPeekQuery<'a> {
    pub(super) scope: &'a str,
    pub(super) employee: &'a Id,
    pub(super) owner: &'a Id,
    pub(super) from: Option<&'a str>,
    pub(super) urgent_only: bool,
    pub(super) after_seq: Option<u64>,
    pub(super) now_utc: &'a str,
}

fn keys(
    db: &Connection,
    mut args: Vec<Value>,
    blocks: Vec<(i64, i64)>,
    query: &UnreadPeekQuery<'_>,
    expired: bool,
) -> Result<Vec<(i64, String)>, EngineError> {
    let limit = if expired { 100 } else { 1 };
    args.extend([
        Value::Integer(i64::from(expired)),
        text(&serde_json::json!(blocks).to_string()),
        Value::Integer(limit),
    ]);
    args.push(text(query.owner.as_str()));
    let (index, sender_filter) = if let Some(from) = query.from {
        args.push(text(from));
        (SENDER_INDEX, format!(" AND e.sender = ?{}", args.len()))
    } else {
        (ORIGIN_INDEX, String::new())
    };
    let urgency = if query.urgent_only {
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
                      AND (e.is_announcement = 0 OR e.sender = ?7)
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

/// Seeks the earliest live unread delivery strictly after `after_seq` in ascending `wire_seq`
/// (`local_seq`) order using `messaging_recipient_order` (`messaging_recipient_state_wire` or
/// `messaging_recipient_unread_sender_wire`) so cursored `msg.wait` / `msg watch` callers stay
/// O(log N) even on `after_seq = 0` with an empty or sparse inbox in a large organization, and
/// never skip multi-office messages whose `origin_sequence` differs from `wire_seq`.
fn select_current_after_seq(
    db: &Connection,
    query: &UnreadPeekQuery<'_>,
    after_seq: u64,
    now: Option<i64>,
) -> Result<Option<String>, EngineError> {
    let seq_i64 = i64::try_from(after_seq).unwrap_or(i64::MAX);
    let mut args = vec![
        text(query.scope),
        text(query.employee.as_str()),
        Value::Integer(seq_i64),
        text(query.owner.as_str()),
        now.map_or(Value::Null, Value::Integer),
    ];
    let (index, sender_filter) = if let Some(from) = query.from {
        // `messaging_recipient_order.sender_employee_id` stores `''` for office-sent messages
        // (coalesced from `messages.sender_employee_id`), whereas `query.from` uses `"office"`.
        let sender_key = if from == org_proto::msg::OFFICE_SENDER {
            ""
        } else {
            from
        };
        args.push(text(sender_key));
        (
            "messaging_recipient_unread_sender_wire",
            format!(" AND r.sender_employee_id = ?{}", args.len()),
        )
    } else {
        ("messaging_recipient_state_wire", String::new())
    };
    let urgent_filter = if query.urgent_only {
        " AND r.notify_urgent = 1"
    } else {
        ""
    };
    one(
        db,
        &format!(
            "SELECT r.message_id
               FROM messaging_recipient_order r INDEXED BY {index}
               JOIN message_recipient_states s
                 ON s.organization_id = r.organization_id
                AND s.message_id = r.message_id
                AND s.employee_id = r.employee_id
               JOIN messages m
                 ON m.organization_id = r.organization_id
                AND m.id = r.message_id
              WHERE r.organization_id = ?1
                AND r.employee_id = ?2
                AND r.state = 'unread'{sender_filter}
                AND r.wire_seq > ?3{urgent_filter}
                AND (r.delivered_because IS NOT 'announcement'
                     OR (m.priority = 'urgent' AND coalesce(m.sender_employee_id, 'office') = ?4))
                AND (s.expired_waiting_person != 0
                     OR m.expires_at IS NULL
                     OR (?5 IS NOT NULL
                         AND rfc3339_ms(m.expires_at) IS NOT NULL
                         AND ?5 < rfc3339_ms(m.expires_at) + min(coalesce(m.ttl_ms, 0) / 4, 2000)))
              ORDER BY r.wire_seq ASC, r.message_id ASC
              LIMIT 1"
        ),
        args,
        |row| row.get(0),
    )
}

pub(super) struct UnreadKeys {
    pub(super) current: Option<String>,
    pub(super) expired: Vec<String>,
}

pub(super) fn select(
    db: &Connection,
    query: &UnreadPeekQuery<'_>,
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
        vec![
            text(query.scope),
            text(query.employee.as_str()),
            text(query.now_utc),
        ],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?
    .unwrap_or_default();
    let bounds = first.zip(last);
    let args = vec![
        text(query.scope),
        text(query.employee.as_str()),
        now.map_or(Value::Null, Value::Integer),
    ];
    let current = match query.after_seq {
        Some(after_seq) => select_current_after_seq(db, query, after_seq, now)?,
        None => keys(db, args.clone(), blocks(now, bounds, false), query, false)?
            .pop()
            .map(|(_, id)| id),
    };
    let expired = keys(db, args, blocks(now, bounds, true), query, true)?
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    Ok(UnreadKeys { current, expired })
}
