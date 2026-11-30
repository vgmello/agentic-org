//! Page-scoped history selection before hydrating message files.

use std::collections::BTreeMap;

use org_office::messaging::ports::{ConversationMessageFilter, MessagePosition, SequencedMessage};
use org_proto::attachments::AttachmentFilter;
use org_store::{EngineError, Id};
use rusqlite::{types::Value, Connection};

use super::super::organization::{all, number, one, text, whole};
use super::files::attach_page_files;
use super::rows::{message_row, MSG_SELECT};

const MESSAGE_JOIN: &str =
    " CROSS JOIN messages m ON m.organization_id = h.organization_id AND m.id = h.message_id";
const LOCAL_META_JOIN: &str = " LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id";
const WIRE_SEQUENCE: &str = "h.wire_seq";

pub(super) fn install_attachment_flags(db: &Connection) -> rusqlite::Result<()> {
    // This query layout also stays current when the previous binary writes the same data.
    let refresh = "UPDATE messaging_history_order SET
        has_image = EXISTS (SELECT 1 FROM message_attachments a
            WHERE a.organization_id = messaging_history_order.organization_id
              AND a.message_id = messaging_history_order.message_id
              AND a.media_type GLOB 'image/*'),
        has_file = EXISTS (SELECT 1 FROM message_attachments a
            WHERE a.organization_id = messaging_history_order.organization_id
              AND a.message_id = messaging_history_order.message_id
              AND a.media_type NOT GLOB 'image/*')";
    db.execute_batch(&format!(
        "{refresh} WHERE (organization_id, message_id) IN
            (SELECT organization_id, message_id FROM message_attachments)"
    ))?;
    // Index each supported equality prefix before the chronological columns. The paired
    // index lets a rare combination seek directly even when each flag is common on its own.
    for (suffix, flags) in [
        ("has_image", "has_image"),
        ("has_file", "has_file"),
        ("attachment_flags", "has_image, has_file"),
    ] {
        db.execute_batch(&format!(
            "CREATE INDEX messaging_history_by_{suffix} ON messaging_history_order
                (organization_id, conversation_id, {flags}, created_at, local_seq, message_id);
             CREATE INDEX messaging_thread_history_by_{suffix} ON messaging_history_order
                (organization_id, conversation_id, thread_id, {flags}, created_at, local_seq, message_id);"
        ))?;
    }
    for (event, row) in [("INSERT", "new"), ("DELETE", "old")] {
        db.execute_batch(&format!(
            "CREATE TRIGGER messaging_history_attachment_{event} AFTER {event} ON message_attachments
             BEGIN {refresh}
                WHERE organization_id = {row}.organization_id AND message_id = {row}.message_id;
             END;"
        ))?;
    }
    db.execute_batch(&format!(
        "CREATE TRIGGER messaging_history_attachment_update AFTER UPDATE ON message_attachments
         WHEN (old.organization_id, old.message_id, old.media_type)
              IS NOT (new.organization_id, new.message_id, new.media_type)
         BEGIN {refresh}
             WHERE (organization_id, message_id) IN
                 ((old.organization_id, old.message_id), (new.organization_id, new.message_id));
         END;"
    ))
}

fn filtered(
    sql: &mut String,
    args: &mut Vec<Value>,
    filter: ConversationMessageFilter<'_>,
    index: &str,
    hydrate: bool,
) -> Result<(), EngineError> {
    sql.push_str(&format!(
        " FROM messaging_history_order h INDEXED BY {index}"
    ));
    // The history projection already has the sender and order keys. Only the
    // top-level predicate or message hydration needs the original message row.
    let needs_message = hydrate || filter.top_level_only;
    if needs_message {
        sql.push_str(MESSAGE_JOIN);
    }
    if hydrate {
        sql.push_str(LOCAL_META_JOIN);
    }
    sql.push_str(" WHERE h.organization_id = ?1 AND h.conversation_id = ?2");
    if let Some(thread) = filter.thread_id {
        sql.push_str(" AND h.thread_id = ?");
        args.push(text(thread));
    }
    if let Some(after) = filter.after_time {
        sql.push_str(" AND h.created_at > ?");
        args.push(text(after));
    }
    if let Some(after) = filter.after_position {
        sql.push_str(" AND (h.created_at, h.local_seq, h.message_id) > (?, ?, ?)");
        args.extend([
            text(&after.created_at),
            whole(after.local_seq)?,
            text(&after.id),
        ]);
    }
    if let Some(before) = filter
        .before_sequence
        .and_then(|seq| i64::try_from(seq).ok())
    {
        sql.push_str(&format!(" AND {WIRE_SEQUENCE} < ?"));
        args.push(Value::Integer(before));
    }
    if let Some(member) = filter.skip_sender {
        sql.push_str(if needs_message {
            " AND m.sender_employee_id IS NOT ?"
        } else {
            // The projection stores a missing sender as the empty string.
            " AND h.sender_employee_id != ?"
        });
        args.push(text(member.as_str()));
    }
    if filter.top_level_only {
        sql.push_str(
            " AND (m.thread_root_id IS NULL OR m.thread_root_id = m.id OR m.also_in_channel = 1)",
        );
    }
    for (column, want) in [
        ("has_image", filter.attachments.has_image),
        ("has_file", filter.attachments.has_file),
    ] {
        if let Some(want) = want {
            sql.push_str(&format!(" AND h.{column} = {}", u8::from(want)));
        }
    }
    Ok(())
}

fn chronological_index(filter: ConversationMessageFilter<'_>) -> &'static str {
    match (
        filter.thread_id.is_some(),
        filter.attachments.has_image.is_some(),
        filter.attachments.has_file.is_some(),
    ) {
        (true, true, true) => "messaging_thread_history_by_attachment_flags",
        (false, true, true) => "messaging_history_by_attachment_flags",
        (true, true, false) => "messaging_thread_history_by_has_image",
        (false, true, false) => "messaging_history_by_has_image",
        (true, false, true) => "messaging_thread_history_by_has_file",
        (false, false, true) => "messaging_history_by_has_file",
        (true, false, false) => "messaging_history_by_thread",
        (false, false, false) => "messaging_history_by_conversation",
    }
}

pub(super) fn filter_attachments(sql: &mut String, attachments: AttachmentFilter) {
    for (image, want) in [(true, attachments.has_image), (false, attachments.has_file)] {
        if let Some(want) = want {
            sql.push_str(if want {
                " AND EXISTS("
            } else {
                " AND NOT EXISTS("
            });
            sql.push_str(
                "SELECT 1 FROM message_attachments a \
                WHERE a.organization_id = m.organization_id AND a.message_id = m.id",
            );
            sql.push_str(if image {
                " AND a.media_type GLOB 'image/*')"
            } else {
                " AND a.media_type NOT GLOB 'image/*')"
            });
        }
    }
}

pub(super) fn page_statement(
    scope: &str,
    conversation_id: &Id,
    filter: ConversationMessageFilter<'_>,
    newest: bool,
    limit: usize,
) -> Result<(String, Vec<Value>), EngineError> {
    let mut sql = format!("SELECT {MSG_SELECT}, {WIRE_SEQUENCE}");
    let mut args = vec![text(scope), text(conversation_id.as_str())];
    filtered(
        &mut sql,
        &mut args,
        filter,
        chronological_index(filter),
        true,
    )?;
    let order = if newest { "DESC" } else { "ASC" };
    sql.push_str(&format!(
        " ORDER BY h.created_at {order}, h.local_seq {order}, h.message_id {order} LIMIT ?"
    ));
    args.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
    Ok((sql, args))
}

pub(super) fn page(
    db: &Connection,
    scope: &str,
    conversation_id: &Id,
    filter: ConversationMessageFilter<'_>,
    newest: bool,
    limit: usize,
) -> Result<Vec<SequencedMessage>, EngineError> {
    let bounded_prefix = if filter
        .before_sequence
        .and_then(|seq| i64::try_from(seq).ok())
        .is_some()
    {
        wire_prefix(db, scope, conversation_id, filter, newest, limit)?
    } else {
        None
    };
    let mut rows = if let Some(rows) = bounded_prefix {
        rows
    } else {
        let (sql, args) = page_statement(scope, conversation_id, filter, newest, limit)?;
        let mut rows = all(db, &sql, args, sequenced_message)?;
        if newest {
            rows.reverse();
        }
        rows
    };
    attach_page_files(db, scope, rows.iter_mut().map(|row| &mut row.message))?;
    Ok(rows)
}

fn sequenced_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<SequencedMessage> {
    Ok(SequencedMessage {
        message: message_row(row)?,
        local_seq: number(row, 25)?,
    })
}

/// An old cursor close to the start of delivery can seek straight to its eligible range.
/// Only sort ordering keys, because a delivery sequence need not follow created_at.
fn wire_prefix(
    db: &Connection,
    scope: &str,
    conversation_id: &Id,
    filter: ConversationMessageFilter<'_>,
    newest: bool,
    limit: usize,
) -> Result<Option<Vec<SequencedMessage>>, EngineError> {
    let window = limit.saturating_mul(8).clamp(64, 1024);
    let index = if filter.thread_id.is_some() {
        "messaging_mailbox_by_thread"
    } else {
        "messaging_conversation_by_wire_sequence"
    };
    let Some(before) = filter
        .before_sequence
        .and_then(|seq| i64::try_from(seq).ok())
    else {
        return Ok(None);
    };
    let mut args = vec![
        text(scope),
        text(conversation_id.as_str()),
        Value::Integer(before),
        Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)),
        whole(window as u64)?,
    ];
    let thread = if let Some(thread) = filter.thread_id {
        args.push(text(thread));
        " AND thread_id = ?6"
    } else {
        ""
    };
    let range = format!(
        "FROM messaging_history_order INDEXED BY {index}
         WHERE organization_id = ?1 AND conversation_id = ?2{thread}"
    );
    // A cursor that excludes at most a page of rows can use the chronological
    // seek directly. Only probe the older range if many newer rows are excluded.
    let use_wire_order = one(
        db,
        &format!(
            "SELECT CASE WHEN EXISTS(SELECT 1 {range} AND wire_seq >= ?3 LIMIT 1 OFFSET ?4)
                         THEN NOT EXISTS(SELECT 1 {range} AND wire_seq < ?3 LIMIT 1 OFFSET ?5)
                         ELSE 0 END"
        ),
        args,
        |row| row.get::<_, bool>(0),
    )?
    .unwrap_or(false);
    if !use_wire_order {
        return Ok(None);
    }
    let mut sql = "SELECT h.created_at, h.local_seq, h.message_id".to_owned();
    let mut args = vec![text(scope), text(conversation_id.as_str())];
    filtered(&mut sql, &mut args, filter, index, false)?;
    let mut positions = all(db, &sql, args, |row| {
        Ok(MessagePosition {
            created_at: row.get(0)?,
            local_seq: number(row, 1)?,
            id: row.get(2)?,
        })
    })?;
    positions.sort_unstable();
    let first = if newest {
        positions.len().saturating_sub(limit)
    } else {
        0
    };
    let ids: Vec<_> = positions
        .iter()
        .skip(first)
        .take(limit)
        .map(|pos| pos.id.as_str())
        .collect();
    if ids.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let json_ids = serde_json::to_string(&ids).expect("message IDs serialize");
    let ranks: BTreeMap<_, _> = ids
        .into_iter()
        .enumerate()
        .map(|(rank, id)| (id, rank))
        .collect();
    let mut rows = all(
        db,
        &format!("SELECT {MSG_SELECT}, coalesce(lm.local_seq, m.origin_sequence)
          FROM json_each(?2) wanted
          CROSS JOIN messages m ON m.organization_id = ?1 AND m.id = wanted.value
          LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id"),
        vec![text(scope), text(&json_ids)],
        sequenced_message,
    )?;
    rows.sort_unstable_by_key(|row| ranks[row.message.id.as_str()]);
    Ok(Some(rows))
}

pub(super) fn count(
    db: &Connection,
    scope: &str,
    conversation_id: &Id,
    filter: ConversationMessageFilter<'_>,
) -> Result<u64, EngineError> {
    let mut sql = "SELECT count(*)".to_owned();
    let mut args = vec![text(scope), text(conversation_id.as_str())];
    filtered(
        &mut sql,
        &mut args,
        filter,
        chronological_index(filter),
        false,
    )?;
    Ok(one(db, &sql, args, |row| number(row, 0))?.unwrap_or_default())
}
