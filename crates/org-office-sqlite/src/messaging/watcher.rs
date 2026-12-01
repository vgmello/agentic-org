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
    context.sort_by(|a, b| (&b.created_at, &b.id).cmp(&(&a.created_at, &a.id)));
    context.truncate(query.context_limit);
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
    let unordered: BTreeSet<String> = all(
        db,
        "SELECT origin_key FROM messaging_unordered_channel_origins
         WHERE organization_id = ?1 AND conversation_id = ?2",
        vec![text(scope), text(conversation.as_str())],
        |row| row.get(0),
    )?
    .into_iter()
    .collect();
    let mut context = Vec::new();
    for (origin, watermark) in origins {
        let order = if unordered.contains(&origin) {
            // Seek the judged sequence prefix first. Newer pending messages
            // stay outside the chronological top-N selection.
            "m.created_at DESC, m.id DESC"
        } else {
            "m.origin_sequence DESC"
        };
        let sql = format!(
            "{} AND m.origin_sequence <= ?4 ORDER BY {order} LIMIT ?5",
            channel_rows(ORIGIN_SEQUENCE_INDEX)
        );
        context.extend(all(
            db,
            &sql,
            vec![
                text(scope),
                text(conversation.as_str()),
                text(&origin),
                Value::Integer(i64::try_from(watermark).unwrap_or(i64::MAX)),
                Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)),
            ],
            message_row,
        )?);
    }
    Ok(context)
}
