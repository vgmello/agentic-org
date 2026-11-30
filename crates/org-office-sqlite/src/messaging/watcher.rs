//! Indexed per-origin prefixes and judged context for a channel watcher pass.

use org_office::messaging::{
    ports::{ChannelOrigin, ChannelWatchQuery},
    records::MessageRecord,
};
use org_store::{EngineError, Id};
use rusqlite::{types::Value, Connection};

use super::super::organization::{all, number, text};
use super::files::attach_page_files;
use super::rows::{foreign_col, message_row, MSG_SELECT};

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

pub(super) fn candidates(
    db: &Connection,
    scope: &str,
    conversation: &Id,
    query: ChannelWatchQuery<'_>,
) -> Result<Vec<MessageRecord>, EngineError> {
    let base = format!(
        "SELECT {MSG_SELECT} FROM messages m
         LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id
         WHERE m.organization_id = ?1 AND m.conversation_id = ?2
           AND (m.origin_office_id || ':' || m.origin_incarnation) = ?3
           AND (m.thread_root_id IS NULL OR m.also_in_channel = 1)"
    );
    let pending_sql = format!(
        "{base} AND m.origin_sequence > ?4
         AND m.id NOT IN (SELECT value FROM json_each(?5))
         ORDER BY m.origin_sequence, m.id LIMIT ?6"
    );
    let context_sql = format!(
        "{base} AND m.origin_sequence <= ?4 ORDER BY m.created_at DESC, m.id DESC LIMIT ?5"
    );
    let questions = serde_json::to_string(query.open_questions).expect("question IDs serialize");
    let mut pending = Vec::new();
    let mut context = Vec::new();
    for origin in origins(db, scope, conversation)? {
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
            let mut values = common();
            values.push(Value::Integer(
                i64::try_from(query.context_limit).unwrap_or(i64::MAX),
            ));
            context.extend(all(db, &context_sql, values, message_row)?);
        }
    }
    context.sort_by(|a, b| (&b.created_at, &b.id).cmp(&(&a.created_at, &a.id)));
    context.truncate(query.context_limit);
    context.append(&mut pending);
    attach_page_files(db, scope, &mut context)?;
    Ok(context)
}
