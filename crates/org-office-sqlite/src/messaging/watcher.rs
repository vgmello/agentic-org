//! Indexed per-origin prefixes and judged context for a channel watcher pass.

use std::collections::BTreeSet;

use org_office::messaging::{
    ports::{ChannelOrigin, ChannelWatchQuery},
    records::MessageRecord,
};
use org_store::{EngineError, Id};
use rusqlite::{types::Value, Connection};

use super::super::organization::{all, number, text};
use super::files::attach_page_files;
use super::rows::{foreign_col, message_row, MSG_SELECT};

/// When an origin delivers in display order, the judged context is a sequence-index seek.
/// An inversion permanently opts that origin into the chronological query until rebuild.
pub(super) fn install_origin_order(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE messaging_unordered_channel_origins (
           organization_id TEXT NOT NULL,
           conversation_id TEXT NOT NULL,
           origin_key TEXT NOT NULL,
           PRIMARY KEY (organization_id, conversation_id, origin_key)
         ) STRICT, WITHOUT ROWID;
         INSERT OR IGNORE INTO messaging_unordered_channel_origins
         SELECT organization_id, conversation_id, origin_key FROM (
           SELECT organization_id, conversation_id, origin_office_id || ':' || origin_incarnation AS origin_key,
                  created_at, id, lag(created_at) OVER ordering AS previous_at, lag(id) OVER ordering AS previous_id
             FROM messages
             WINDOW ordering AS (PARTITION BY organization_id, conversation_id, origin_office_id, origin_incarnation
                                  ORDER BY origin_sequence)
         ) WHERE (created_at, id) < (previous_at, previous_id);",
    )?;
    let scope = "m.organization_id = new.organization_id AND m.conversation_id = new.conversation_id
          AND (m.origin_office_id || ':' || m.origin_incarnation) = (new.origin_office_id || ':' || new.origin_incarnation)";
    let detect = format!(
        "INSERT OR IGNORE INTO messaging_unordered_channel_origins
           SELECT new.organization_id, new.conversation_id, new.origin_office_id || ':' || new.origin_incarnation
           WHERE (new.created_at, new.id) < (SELECT m.created_at, m.id FROM messages m
                    WHERE {scope} AND m.origin_sequence < new.origin_sequence ORDER BY m.origin_sequence DESC LIMIT 1)
              OR (new.created_at, new.id) > (SELECT m.created_at, m.id FROM messages m
                    WHERE {scope} AND m.origin_sequence > new.origin_sequence ORDER BY m.origin_sequence LIMIT 1);"
    );
    db.execute_batch(&format!(
        "CREATE TRIGGER messaging_origin_order_insert AFTER INSERT ON messages BEGIN {detect} END;
         CREATE TRIGGER messaging_origin_order_update AFTER UPDATE ON messages
           WHEN (old.created_at, old.id, old.conversation_id, old.origin_office_id, old.origin_incarnation, old.origin_sequence)
              IS NOT (new.created_at, new.id, new.conversation_id, new.origin_office_id, new.origin_incarnation, new.origin_sequence)
           BEGIN {detect} END;"
    ))
}

/// Chronological seeks for complete origin-sequence ranges. Only origins with
/// an inversion need this projection. Each level groups ranges of 16 at a time.
pub(super) fn install_context_blocks(db: &Connection) -> rusqlite::Result<()> {
    let select = "SELECT m.organization_id, m.conversation_id, o.origin_key, levels.value,
                         (m.origin_sequence - 1) >> levels.value, m.created_at, m.id
                    FROM messages m JOIN messaging_unordered_channel_origins o
                      ON o.organization_id = m.organization_id AND o.conversation_id = m.conversation_id
                     AND o.origin_key = (m.origin_office_id || ':' || m.origin_incarnation)
                    CROSS JOIN json_each('[0,4,8,12,16,20,24,28,32,36,40,44,48,52,56,60]') levels
                   WHERE (m.thread_root_id IS NULL OR m.also_in_channel = 1)";
    let insert = "INSERT OR IGNORE INTO messaging_watcher_context_blocks";
    let put_message =
        format!("{insert} {select} AND m.organization_id = new.organization_id AND m.id = new.id;");
    let delete_message = "DELETE FROM messaging_watcher_context_blocks
                            WHERE organization_id = old.organization_id AND message_id = old.id;";
    db.execute_batch(&format!(
        "CREATE TABLE messaging_watcher_context_blocks (
           organization_id TEXT NOT NULL, conversation_id TEXT NOT NULL, origin_key TEXT NOT NULL,
           shift INTEGER NOT NULL, bucket INTEGER NOT NULL, created_at TEXT NOT NULL, message_id TEXT NOT NULL,
           PRIMARY KEY (organization_id, conversation_id, origin_key, shift, bucket, created_at, message_id)
         ) STRICT, WITHOUT ROWID;
         CREATE INDEX messaging_watcher_context_by_message
           ON messaging_watcher_context_blocks(organization_id, message_id);
         {insert} {select};
         CREATE TRIGGER messaging_watcher_context_inversion AFTER INSERT ON messaging_unordered_channel_origins
           BEGIN
             {insert} {select} AND o.organization_id = new.organization_id
               AND o.conversation_id = new.conversation_id AND o.origin_key = new.origin_key;
           END;
         CREATE TRIGGER messaging_watcher_context_insert AFTER INSERT ON messages
           BEGIN {put_message} END;
         CREATE TRIGGER messaging_watcher_context_update AFTER UPDATE ON messages
           WHEN (old.organization_id, old.id, old.conversation_id, old.origin_office_id, old.origin_incarnation,
                 old.origin_sequence, old.created_at, old.thread_root_id, old.also_in_channel)
              IS NOT (new.organization_id, new.id, new.conversation_id, new.origin_office_id, new.origin_incarnation,
                      new.origin_sequence, new.created_at, new.thread_root_id, new.also_in_channel)
           BEGIN {delete_message} {put_message} END;
         CREATE TRIGGER messaging_watcher_context_delete AFTER DELETE ON messages
           BEGIN {delete_message} END;"
    ))
}

pub(super) fn origins(
    db: &Connection,
    scope: &str,
    conversation: &Id,
) -> Result<Vec<ChannelOrigin>, EngineError> {
    all(
        db,
        "WITH RECURSIVE origins(key) AS (
           SELECT (SELECT origin_office_id || ':' || origin_incarnation FROM messages
                   WHERE organization_id = ?1 AND conversation_id = ?2
                   ORDER BY origin_office_id || ':' || origin_incarnation LIMIT 1)
           UNION ALL
           SELECT (SELECT origin_office_id || ':' || origin_incarnation FROM messages
                   WHERE organization_id = ?1 AND conversation_id = ?2
                     AND (origin_office_id || ':' || origin_incarnation) > origins.key
                   ORDER BY origin_office_id || ':' || origin_incarnation LIMIT 1)
             FROM origins WHERE origins.key IS NOT NULL
         )
         SELECT key, (SELECT max(origin_sequence) FROM messages
                      WHERE organization_id = ?1 AND conversation_id = ?2
                        AND (origin_office_id || ':' || origin_incarnation) = origins.key)
           FROM origins WHERE key IS NOT NULL",
        vec![text(scope), text(conversation.as_str())],
        |row| {
            let key: String = row.get(0)?;
            let (office_id, incarnation) = key
                .split_once(':')
                .ok_or_else(|| foreign_col(0, "origin key"))?;
            Ok(ChannelOrigin {
                office_id: Id::parse(office_id).map_err(|_| foreign_col(0, "origin office"))?,
                incarnation: incarnation.to_owned(),
                sequence: number(row, 1)?,
            })
        },
    )
}

const ORIGIN_SEQUENCE_INDEX: &str = "watchable_messages_by_channel_origin";

fn channel_rows(index: &str) -> String {
    format!(
        "SELECT {MSG_SELECT} FROM messages m INDEXED BY {index}
         LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id
         WHERE m.organization_id = ?1 AND m.conversation_id = ?2
           AND (m.origin_office_id || ':' || m.origin_incarnation) = ?3
           AND (m.thread_root_id IS NULL OR m.also_in_channel = 1)"
    )
}

pub(super) fn candidates(
    db: &Connection,
    scope: &str,
    conversation: &Id,
    query: ChannelWatchQuery<'_>,
) -> Result<Vec<MessageRecord>, EngineError> {
    let pending_sql = format!(
        "{} AND m.origin_sequence > ?4
         AND m.id NOT IN (SELECT value FROM json_each(?5))
         ORDER BY m.origin_sequence LIMIT ?6",
        channel_rows(ORIGIN_SEQUENCE_INDEX)
    );
    let origins = origins(db, scope, conversation)?;
    let questions = serde_json::to_string(query.open_questions).expect("question IDs serialize");
    let mut pending = Vec::new();
    let mut judged_origins = Vec::new();
    for origin in origins {
        let key = format!("{}:{}", origin.office_id, origin.incarnation);
        let watermark = query.watermarks.get(&key).copied().unwrap_or_default();
        let common = || {
            vec![
                text(scope),
                text(conversation.as_str()),
                text(&key),
                Value::Integer(i64::try_from(watermark).unwrap_or(i64::MAX)),
            ]
        };
        if origin.sequence > watermark && query.per_origin_limit > 0 {
            let mut values = common();
            values.extend([
                text(&questions),
                Value::Integer(i64::try_from(query.per_origin_limit).unwrap_or(i64::MAX)),
            ]);
            pending.extend(all(db, &pending_sql, values, message_row)?);
        }
        if watermark > 0 && query.context_limit > 0 {
            judged_origins.push((key, watermark));
        }
    }
    if pending.is_empty() {
        return Ok(pending);
    }
    let mut context = judged_context(db, scope, conversation, judged_origins, query.context_limit)?;
    context.append(&mut pending);
    attach_page_files(db, scope, &mut context)?;
    Ok(context)
}

fn judged_context(
    db: &Connection,
    scope: &str,
    conversation: &Id,
    origins: Vec<(String, u64)>,
    limit: usize,
) -> Result<Vec<MessageRecord>, EngineError> {
    if origins.is_empty() {
        return Ok(Vec::new());
    }
    let unordered: BTreeSet<String> = all(
        db,
        "SELECT origin_key FROM messaging_unordered_channel_origins
         WHERE organization_id = ?1 AND conversation_id = ?2",
        vec![text(scope), text(conversation.as_str())],
        |row| row.get(0),
    )?
    .into_iter()
    .collect();
    let inputs: Vec<_> = origins
        .into_iter()
        .map(|(origin, watermark)| {
            let watermark = i64::try_from(watermark).unwrap_or(i64::MAX);
            let blocks = unordered
                .contains(&origin)
                .then(|| context_blocks(watermark));
            serde_json::json!([origin, watermark, blocks])
        })
        .collect();
    all(
        db,
        &judged_context_sql(),
        vec![
            text(scope),
            text(conversation.as_str()),
            text(&serde_json::json!(inputs).to_string()),
            Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)),
        ],
        message_row,
    )
}

/// Split `[0, watermark)` into complete indexed ranges of zero-based sequences.
fn context_blocks(watermark: i64) -> Vec<[u64; 2]> {
    let mut remaining = watermark as u64;
    let mut start = 0;
    let mut blocks = Vec::new();
    while remaining > 0 {
        let shift = (63 - remaining.leading_zeros()) / 4 * 4;
        let size = 1 << shift;
        blocks.push([u64::from(shift), start >> shift]);
        start += size;
        remaining -= size;
    }
    blocks
}

fn judged_context_sql() -> String {
    // Any row beyond the limit in one ordered origin or range already has that
    // many rows ahead of it globally. Combine only keys and hydrate the winners.
    format!(
        "WITH windows AS MATERIALIZED (
           SELECT json_extract(value, '$[0]') AS origin_key, json_extract(value, '$[1]') AS watermark,
                  json_extract(value, '$[2]') AS blocks FROM json_each(?3)
         ), candidates(message_id, created_at) AS (
           SELECT json_extract(candidate.value, '$[0]'), json_extract(candidate.value, '$[1]')
             FROM windows w CROSS JOIN json_each((
               SELECT json_group_array(json_array(id, created_at)) FROM (
                 SELECT m.id, m.created_at FROM messages m INDEXED BY {ORIGIN_SEQUENCE_INDEX}
                  WHERE m.organization_id = ?1 AND m.conversation_id = ?2
                    AND (m.origin_office_id || ':' || m.origin_incarnation) = w.origin_key
                    AND (m.thread_root_id IS NULL OR m.also_in_channel = 1)
                    AND m.origin_sequence <= w.watermark
                  ORDER BY m.origin_sequence DESC LIMIT ?4
               )
             )) candidate WHERE w.blocks IS NULL
           UNION ALL
           SELECT json_extract(candidate.value, '$[0]'), json_extract(candidate.value, '$[1]')
             FROM windows w CROSS JOIN json_each(w.blocks) ranges CROSS JOIN json_each((
               SELECT json_group_array(json_array(message_id, created_at)) FROM (
                 SELECT message_id, created_at FROM messaging_watcher_context_blocks
                  WHERE organization_id = ?1 AND conversation_id = ?2 AND origin_key = w.origin_key
                    AND shift = json_extract(ranges.value, '$[0]')
                    AND bucket = json_extract(ranges.value, '$[1]')
                  ORDER BY created_at DESC, message_id DESC LIMIT ?4
               )
             )) candidate
         ), picked AS MATERIALIZED (
           SELECT message_id, created_at FROM candidates ORDER BY created_at DESC, message_id DESC LIMIT ?4
         )
         SELECT {MSG_SELECT} FROM picked CROSS JOIN messages m
           ON m.organization_id = ?1 AND m.id = picked.message_id
         LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id
         ORDER BY picked.created_at DESC, picked.message_id DESC"
    )
}
