//! Page-scoped history selection before hydrating message files.

use org_office::messaging::ports::{ConversationMessageFilter, SequencedMessage};
use org_proto::attachments::AttachmentFilter;
use org_store::{EngineError, Id};
use rusqlite::{types::Value, Connection};

use super::super::organization::{all, number, one, text, whole};
use super::files::attach_page_files;
use super::rows::{message_row, MSG_SELECT};

const FROM: &str = " CROSS JOIN messages m ON m.organization_id = h.organization_id AND m.id = h.message_id \
    LEFT JOIN messaging_local_meta lm ON lm.organization_id = m.organization_id AND lm.message_id = m.id \
    WHERE h.organization_id = ?1 AND h.conversation_id = ?2";
const WIRE_SEQUENCE: &str = "h.wire_seq";

fn filtered(
    sql: &mut String,
    args: &mut Vec<Value>,
    filter: ConversationMessageFilter<'_>,
) -> Result<(), EngineError> {
    let index = if filter.thread_id.is_some() {
        "messaging_history_by_thread"
    } else {
        "messaging_history_by_conversation"
    };
    sql.push_str(&format!(
        " FROM messaging_history_order h INDEXED BY {index}{FROM}"
    ));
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
        sql.push_str(" AND m.sender_employee_id IS NOT ?");
        args.push(text(member.as_str()));
    }
    if filter.top_level_only {
        sql.push_str(
            " AND (m.thread_root_id IS NULL OR m.thread_root_id = m.id OR m.also_in_channel = 1)",
        );
    }
    filter_attachments(sql, filter.attachments);
    Ok(())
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
    filtered(&mut sql, &mut args, filter)?;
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
    let (sql, args) = page_statement(scope, conversation_id, filter, newest, limit)?;
    let mut rows = all(db, &sql, args, |row| {
        Ok(SequencedMessage {
            message: message_row(row)?,
            local_seq: number(row, 25)?,
        })
    })?;
    if newest {
        rows.reverse();
    }
    attach_page_files(db, scope, rows.iter_mut().map(|row| &mut row.message))?;
    Ok(rows)
}

pub(super) fn count(
    db: &Connection,
    scope: &str,
    conversation_id: &Id,
    filter: ConversationMessageFilter<'_>,
) -> Result<u64, EngineError> {
    let mut sql = "SELECT count(*)".to_owned();
    let mut args = vec![text(scope), text(conversation_id.as_str())];
    filtered(&mut sql, &mut args, filter)?;
    Ok(one(db, &sql, args, |row| number(row, 0))?.unwrap_or_default())
}
