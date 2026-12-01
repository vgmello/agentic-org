//! Page-scoped history selection before hydrating message files.

use std::collections::{BTreeMap, BTreeSet};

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
const SENDER_ORDER_INDEX: &str = "messaging_history_sender_order";
const TOP_LEVEL_SENDER_ORDER_INDEX: &str = "messaging_history_sender_order_top_level";
const FACET_SENDER_ORDER_INDEX: &str = "messaging_history_sender_by_facet";
const THREAD_FACET_SENDER_ORDER_INDEX: &str = "messaging_thread_history_sender_by_facet";
const PAGE_FACET: &str = "(has_image + 2 * has_file + 4 * top_level)";
const TOP_LEVEL_MESSAGE: &str =
    "(m.thread_root_id IS NULL OR m.thread_root_id = m.id OR m.also_in_channel = 1)";

pub(super) fn has_sender_order(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT count(*) = 2 FROM sqlite_schema WHERE name IN (?1, ?2)",
        [SENDER_ORDER_INDEX, TOP_LEVEL_SENDER_ORDER_INDEX],
        |row| row.get(0),
    )
}

pub(super) fn install_sender_order(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS {SENDER_ORDER_INDEX} ON messaging_history_order
           (organization_id, conversation_id, sender_employee_id, created_at, local_seq, message_id);"
    ))?;
    if has_sender_order(db)? {
        return Ok(());
    }
    let index_keys =
        "organization_id, conversation_id, sender_employee_id, created_at, local_seq, message_id";
    let top_level = format!(
        "EXISTS(SELECT 1 FROM messages m WHERE m.organization_id = messaging_history_order.organization_id
                  AND m.id = messaging_history_order.message_id AND {TOP_LEVEL_MESSAGE})"
    );
    let update = format!("UPDATE messaging_history_order SET top_level = {top_level}");
    db.execute_batch(&format!(
        "ALTER TABLE messaging_history_order ADD COLUMN top_level INTEGER NOT NULL DEFAULT 0;
         {update} WHERE {top_level};
         CREATE INDEX {TOP_LEVEL_SENDER_ORDER_INDEX} ON messaging_history_order ({index_keys})
           WHERE top_level = 1;
         CREATE TRIGGER messaging_history_top_level_insert AFTER INSERT ON messaging_history_order
           BEGIN {update} WHERE organization_id = new.organization_id AND message_id = new.message_id
               AND {top_level}; END;
         CREATE TRIGGER messaging_history_top_level_visibility
           AFTER UPDATE OF thread_root_id, also_in_channel ON messages
           WHEN new.thread_root_id IS NOT old.thread_root_id OR new.also_in_channel IS NOT old.also_in_channel
           BEGIN {update} WHERE organization_id = new.organization_id AND message_id = new.id; END;"
    ))
}

pub(super) fn has_sender_facet_order(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT count(*) = 2 FROM sqlite_schema WHERE name IN (?1, ?2)",
        [FACET_SENDER_ORDER_INDEX, THREAD_FACET_SENDER_ORDER_INDEX],
        |row| row.get(0),
    )
}

pub(super) fn install_sender_facet_order(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS {FACET_SENDER_ORDER_INDEX} ON messaging_history_order
           (organization_id, conversation_id, {PAGE_FACET}, sender_employee_id, created_at, local_seq, message_id);
         CREATE INDEX IF NOT EXISTS {THREAD_FACET_SENDER_ORDER_INDEX} ON messaging_history_order
           (organization_id, conversation_id, thread_id, {PAGE_FACET}, sender_employee_id, created_at, local_seq, message_id);"
    ))
}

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
    let wire_block = matches!(
        index,
        WIRE_BLOCK_CONVERSATION_INDEX | WIRE_BLOCK_THREAD_INDEX
    );
    if wire_block {
        sql.push_str(&format!(
            " FROM messaging_history_wire_blocks b INDEXED BY {index}
               CROSS JOIN messaging_history_order h
                 ON h.organization_id = b.organization_id AND h.message_id = b.message_id"
        ));
    } else {
        sql.push_str(&format!(
            " FROM messaging_history_order h INDEXED BY {index}"
        ));
    }
    // The history projection already has the sender and order keys. Only the
    // top-level predicate or message hydration needs the original message row.
    let needs_message = hydrate || (filter.top_level_only && !wire_block);
    if needs_message {
        sql.push_str(MESSAGE_JOIN);
    }
    if hydrate {
        sql.push_str(LOCAL_META_JOIN);
    }
    sql.push_str(if wire_block {
        " WHERE b.organization_id = ?1 AND b.conversation_id = ?2"
    } else {
        " WHERE h.organization_id = ?1 AND h.conversation_id = ?2"
    });
    if let Some(thread) = filter.thread_id {
        sql.push_str(if wire_block {
            " AND b.thread_id = ?"
        } else {
            " AND h.thread_id = ?"
        });
        args.push(text(thread));
    }
    let order_alias = if wire_block { "b" } else { "h" };
    if let Some(after) = filter.after_time {
        sql.push_str(&format!(" AND {order_alias}.created_at > ?"));
        args.push(text(after));
    }
    if let Some(after) = filter.after_position {
        sql.push_str(&format!(
            " AND ({order_alias}.created_at, {order_alias}.local_seq, {order_alias}.message_id) > (?, ?, ?)"
        ));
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
    if !wire_block {
        if filter.top_level_only {
            sql.push_str(" AND ");
            sql.push_str(TOP_LEVEL_MESSAGE);
        }
        for (column, want) in [
            ("has_image", filter.attachments.has_image),
            ("has_file", filter.attachments.has_file),
        ] {
            if let Some(want) = want {
                sql.push_str(&format!(" AND h.{column} = {}", u8::from(want)));
            }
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

fn can_seek_catchup_sender(filter: ConversationMessageFilter<'_>) -> bool {
    filter.before_sequence.is_none()
}

fn sender_index(top_level_only: bool) -> (&'static str, &'static str) {
    if top_level_only {
        (TOP_LEVEL_SENDER_ORDER_INDEX, " AND h.top_level = 1")
    } else {
        (SENDER_ORDER_INDEX, "")
    }
}

// Move to the next distinct key with one seek. Even a sender with a long history
// occupies one step, and an empty string is the projected sender of office posts.
fn catchup_senders(scope: &str, facet_parameter: Option<usize>) -> String {
    if let Some(at) = facet_parameter {
        return format!(
            "WITH RECURSIVE senders(facet, sender) AS (
               SELECT facets.value,
                    (SELECT h.sender_employee_id {scope} AND {PAGE_FACET} = facets.value
                     ORDER BY h.sender_employee_id LIMIT 1)
                 FROM json_each(?{at}) facets
               UNION ALL
               SELECT senders.facet,
                    (SELECT h.sender_employee_id {scope} AND {PAGE_FACET} = senders.facet
                      AND h.sender_employee_id > senders.sender ORDER BY h.sender_employee_id LIMIT 1)
                 FROM senders WHERE senders.sender IS NOT NULL
             )"
        );
    }
    format!(
        "WITH RECURSIVE senders(sender) AS (
           SELECT (SELECT h.sender_employee_id {scope} ORDER BY h.sender_employee_id LIMIT 1)
           UNION ALL
           SELECT (SELECT h.sender_employee_id {scope} AND h.sender_employee_id > senders.sender
                    ORDER BY h.sender_employee_id LIMIT 1)
             FROM senders WHERE senders.sender IS NOT NULL
         )"
    )
}

fn sender_window(
    filter: ConversationMessageFilter<'_>,
    args: &mut Vec<Value>,
) -> Result<(String, String), EngineError> {
    let partitioned = filter.thread_id.is_some() || !filter.attachments.is_none();
    let (index, visibility) = if filter.thread_id.is_some() {
        (THREAD_FACET_SENDER_ORDER_INDEX, "")
    } else if partitioned {
        (FACET_SENDER_ORDER_INDEX, "")
    } else {
        sender_index(filter.top_level_only)
    };
    let mut scope = format!(
        "FROM messaging_history_order h INDEXED BY {index}
         WHERE h.organization_id = ?1 AND h.conversation_id = ?2{visibility}"
    );
    if let Some(thread) = filter.thread_id {
        args.push(text(thread));
        scope.push_str(&format!(" AND h.thread_id = ?{}", args.len()));
    }
    let facet_parameter = partitioned.then(|| {
        args.push(text(&admitted_page_flags(filter)));
        args.len()
    });
    let senders = catchup_senders(&scope, facet_parameter);
    let mut window = format!("{scope} AND h.sender_employee_id = senders.sender");
    if partitioned {
        window.push_str(&format!(" AND {PAGE_FACET} = senders.facet"));
    }
    if let Some(after) = filter.after_time {
        args.push(text(after));
        window.push_str(&format!(" AND h.created_at > ?{}", args.len()));
    }
    if let Some(after) = filter.after_position {
        let at = args.len() + 1;
        args.extend([
            text(&after.created_at),
            whole(after.local_seq)?,
            text(&after.id),
        ]);
        window.push_str(&format!(
            " AND (h.created_at, h.local_seq, h.message_id) > (?{at}, ?{}, ?{})",
            at + 1,
            at + 2,
        ));
    }
    Ok((senders, window))
}

pub(super) fn sender_key_statement(
    scope: &str,
    conversation: &Id,
    sender: &Id,
    filter: ConversationMessageFilter<'_>,
    newest: bool,
    limit: usize,
) -> Result<(String, Vec<Value>), EngineError> {
    let mut args = vec![
        text(scope),
        text(conversation.as_str()),
        text(sender.as_str()),
    ];
    let (senders, window) = sender_window(filter, &mut args)?;
    args.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
    let cap = args.len();
    let order = if newest { "DESC" } else { "ASC" };
    let sql = format!(
        "{senders} SELECT json_extract(candidate.value, '$[1]'),
                  json_extract(candidate.value, '$[2]'), json_extract(candidate.value, '$[0]')
             FROM senders CROSS JOIN json_each((
               SELECT json_group_array(json_array(message_id, created_at, local_seq)) FROM (
                 SELECT h.message_id, h.created_at, h.local_seq {window}
                  ORDER BY h.created_at {order}, h.local_seq {order}, h.message_id {order} LIMIT ?{cap}
               )
             )) candidate WHERE senders.sender <> ?3"
    );
    Ok((sql, args))
}

type HistoryPageKey = (String, u64, String);

fn sender_page_prefix(
    db: &Connection,
    scope: &str,
    conversation: &Id,
    sender: &Id,
    filter: ConversationMessageFilter<'_>,
    newest: bool,
    limit: usize,
) -> Result<Option<Vec<HistoryPageKey>>, EngineError> {
    if limit == 0 {
        return Ok(Some(Vec::new()));
    }
    // Probe a fixed multiple of the page size before enumerating sender ranges. Apply
    // the sender and visibility predicates afterwards so the probe cannot scan past it.
    let probe_limit = limit.saturating_mul(2);
    let mut sql = String::from(
        "SELECT h.created_at, h.local_seq, h.message_id, h.sender_employee_id, h.top_level",
    );
    let mut args = vec![text(scope), text(conversation.as_str())];
    filtered(
        &mut sql,
        &mut args,
        ConversationMessageFilter {
            skip_sender: None,
            top_level_only: false,
            ..filter
        },
        chronological_index(filter),
        false,
    )?;
    let order = if newest { "DESC" } else { "ASC" };
    sql.push_str(&format!(
        " ORDER BY h.created_at {order}, h.local_seq {order}, h.message_id {order} LIMIT ?"
    ));
    args.push(Value::Integer(
        i64::try_from(probe_limit).unwrap_or(i64::MAX),
    ));
    let rows = all(db, &sql, args, |row| {
        Ok((
            (row.get(0)?, number(row, 1)?, row.get(2)?),
            row.get::<_, String>(3)?,
            row.get::<_, bool>(4)?,
        ))
    })?;
    let exhausted = rows.len() < probe_limit;
    let keys: Vec<_> = rows
        .into_iter()
        .filter(|(_, author, top_level)| {
            author != sender.as_str() && (!filter.top_level_only || *top_level)
        })
        .take(limit)
        .map(|(key, _, _)| key)
        .collect();
    Ok((exhausted || keys.len() == limit).then_some(keys))
}

fn retain_sender_keys(
    db: &Connection,
    sql: &str,
    args: Vec<Value>,
    newest: bool,
    limit: usize,
) -> Result<Vec<HistoryPageKey>, EngineError> {
    let read = || -> rusqlite::Result<Vec<_>> {
        let mut statement = db.prepare_cached(sql)?;
        let rows = statement.query_map(rusqlite::params_from_iter(args.iter()), |row| {
            Ok((row.get(0)?, number(row, 1)?, row.get(2)?))
        })?;
        let mut keys = BTreeSet::new();
        for row in rows {
            keys.insert(row?);
            if keys.len() > limit {
                let _ = if newest {
                    keys.pop_first()
                } else {
                    keys.pop_last()
                };
            }
        }
        Ok(keys.into_iter().collect())
    };
    read().map_err(|error| super::super::failed(db, "reading catch-up keys", &error))
}

fn sender_page(
    db: &Connection,
    scope: &str,
    conversation: &Id,
    sender: &Id,
    filter: ConversationMessageFilter<'_>,
    newest: bool,
    limit: usize,
) -> Result<Vec<SequencedMessage>, EngineError> {
    let keys = if let Some(mut keys) =
        sender_page_prefix(db, scope, conversation, sender, filter, newest, limit)?
    {
        keys.sort_unstable();
        keys
    } else {
        let (sql, args) = sender_key_statement(scope, conversation, sender, filter, newest, limit)?;
        retain_sender_keys(db, &sql, args, newest, limit)?
    };
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<_> = keys.into_iter().map(|(_, _, id)| id).collect();
    let rows = all(
        db,
        &format!(
            "SELECT {MSG_SELECT}, {WIRE_SEQUENCE}
             FROM json_each(?2) keys CROSS JOIN messaging_history_order h
               ON h.organization_id = ?1 AND h.message_id = keys.value
             {MESSAGE_JOIN} {LOCAL_META_JOIN}"
        ),
        vec![text(scope), text(&serde_json::json!(ids).to_string())],
        sequenced_message,
    )?;
    let mut by_id: BTreeMap<_, _> = rows
        .into_iter()
        .map(|row| (row.message.id.clone(), row))
        .collect();
    Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
}

// Top-level requests use the sender or wire-block seek before reaching this fallback.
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
    let mut rows = if let Some(sender) = filter
        .skip_sender
        .filter(|_| can_seek_catchup_sender(filter))
    {
        sender_page(db, scope, conversation_id, sender, filter, newest, limit)?
    } else if let Some(rows) = wire_prefix(db, scope, conversation_id, filter, newest, limit)? {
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

const WIRE_BLOCK_SHIFTS: [u32; 7] = [9, 17, 25, 33, 41, 49, 57];
const WIRE_BLOCK_CONVERSATION_INDEX: &str = "messaging_history_conversation_wire_block";
const WIRE_BLOCK_THREAD_INDEX: &str = "messaging_history_thread_wire_block";

pub(super) fn install_wire_blocks(db: &Connection) -> rusqlite::Result<()> {
    let shifts = WIRE_BLOCK_SHIFTS
        .map(|shift| format!("({shift})"))
        .join(", ");
    // The three bits encode image, file, and top-level visibility. Each block
    // can seek only the flag combinations the requested page can return.
    let positions = format!(
        "SELECT h.organization_id, h.message_id, h.conversation_id, h.thread_id,
                h.created_at, h.local_seq, levels.column1, h.wire_seq >> levels.column1,
                h.has_image + 2 * h.has_file + CASE WHEN {TOP_LEVEL_MESSAGE} THEN 4 ELSE 0 END
           FROM messaging_history_order h
           JOIN messages m ON m.organization_id = h.organization_id AND m.id = h.message_id
           CROSS JOIN (VALUES {shifts}) levels"
    );
    let refresh = |id| {
        format!(
            "INSERT INTO messaging_history_wire_blocks {positions}
               WHERE h.organization_id = new.organization_id AND h.message_id = {id}
               ON CONFLICT (organization_id, message_id, shift) DO UPDATE SET
                 conversation_id = excluded.conversation_id, thread_id = excluded.thread_id,
                 created_at = excluded.created_at, local_seq = excluded.local_seq, bucket = excluded.bucket,
                 page_flags = excluded.page_flags;"
        )
    };
    let from_history = refresh("new.message_id");
    let from_message = refresh("new.id");
    db.execute_batch(&format!(
        "CREATE TABLE messaging_history_wire_blocks (
           organization_id TEXT NOT NULL,
           message_id TEXT NOT NULL,
           conversation_id TEXT NOT NULL,
           thread_id TEXT NOT NULL,
           created_at TEXT NOT NULL,
           local_seq INTEGER NOT NULL,
           shift INTEGER NOT NULL,
           bucket INTEGER NOT NULL,
           page_flags INTEGER NOT NULL CHECK (page_flags BETWEEN 0 AND 7),
           PRIMARY KEY (organization_id, message_id, shift),
           FOREIGN KEY (organization_id, message_id)
             REFERENCES messaging_history_order(organization_id, message_id)
             ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
         ) STRICT, WITHOUT ROWID;
         INSERT INTO messaging_history_wire_blocks {positions};
         CREATE INDEX {WIRE_BLOCK_CONVERSATION_INDEX} ON messaging_history_wire_blocks
           (organization_id, conversation_id, shift, bucket, page_flags, created_at, local_seq, message_id);
         CREATE INDEX {WIRE_BLOCK_THREAD_INDEX} ON messaging_history_wire_blocks
           (organization_id, conversation_id, thread_id, shift, bucket, page_flags, created_at, local_seq, message_id);
         CREATE TRIGGER messaging_history_wire_blocks_insert AFTER INSERT ON messaging_history_order
           BEGIN {from_history} END;
         CREATE TRIGGER messaging_history_wire_blocks_update
           AFTER UPDATE OF conversation_id, thread_id, created_at, local_seq, wire_seq, has_image, has_file
           ON messaging_history_order
           WHEN new.conversation_id IS NOT old.conversation_id OR new.thread_id IS NOT old.thread_id
             OR new.created_at IS NOT old.created_at OR new.local_seq IS NOT old.local_seq
             OR new.wire_seq IS NOT old.wire_seq OR new.has_image IS NOT old.has_image
             OR new.has_file IS NOT old.has_file
           BEGIN {from_history} END;
         CREATE TRIGGER messaging_history_wire_blocks_visibility
           AFTER UPDATE OF thread_root_id, also_in_channel ON messages
           WHEN new.thread_root_id IS NOT old.thread_root_id OR new.also_in_channel IS NOT old.also_in_channel
           BEGIN {from_message} END;"
    ))
}

/// Cover the prefix with disjoint complete blocks, largest first, and one
/// partial block. At most 255 blocks per level are needed for any wire range.
fn wire_blocks(before: i64) -> Vec<(u32, i64)> {
    let mut blocks = Vec::new();
    let mut covered = 0;
    for shift in WIRE_BLOCK_SHIFTS.into_iter().rev() {
        let end = before >> shift;
        blocks.extend((covered >> shift..end).map(|bucket| (shift, bucket)));
        covered = end << shift;
    }
    let smallest = WIRE_BLOCK_SHIFTS[0];
    if covered < before {
        blocks.push((smallest, covered >> smallest));
    }
    blocks
}

/// Near the recent end, seek by time. Near the old end, sort a small wire prefix.
/// In between, merge chronological candidates from the occupied eligible wire blocks.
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
    let before = filter
        .before_sequence
        .and_then(|seq| i64::try_from(seq).ok());
    let range_size = if filter.top_level_only {
        // Top-level visibility needs its own seek even without a cursor.
        2
    } else if let Some(before) = before {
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
        // Probe only the short ends of the wire index. Both probes stop at a
        // fixed offset before choosing a traversal for the page.
        one(
            db,
            &format!(
                "SELECT CASE WHEN NOT EXISTS(SELECT 1 {range} AND wire_seq >= ?3 LIMIT 1 OFFSET ?4)
                             THEN 0
                             WHEN NOT EXISTS(SELECT 1 {range} AND wire_seq < ?3 LIMIT 1 OFFSET ?5)
                             THEN 1 ELSE 2 END"
            ),
            args,
            |row| row.get::<_, u8>(0),
        )?
        .unwrap_or(0)
    } else {
        return Ok(None);
    };
    let mut args = vec![text(scope), text(conversation_id.as_str())];
    let mut sql = "SELECT h.created_at, h.local_seq, h.message_id".to_owned();
    match range_size {
        0 => return Ok(None),
        1 => filtered(&mut sql, &mut args, filter, index, false)?,
        _ => {
            let block_index = if filter.thread_id.is_some() {
                WIRE_BLOCK_THREAD_INDEX
            } else {
                WIRE_BLOCK_CONVERSATION_INDEX
            };
            let blocks = before.map_or_else(
                || {
                    let shift = WIRE_BLOCK_SHIFTS[WIRE_BLOCK_SHIFTS.len() - 1];
                    (0..=(i64::MAX >> shift))
                        .map(|bucket| (shift, bucket))
                        .collect()
                },
                wire_blocks,
            );
            args.push(text(
                &serde_json::to_string(&blocks).expect("wire blocks serialize"),
            ));
            args.push(text(&admitted_page_flags(filter)));
            filtered(&mut sql, &mut args, filter, block_index, false)?;
            let order = if newest { "DESC" } else { "ASC" };
            // Every global top-K row is in its block's top K. Each block
            // seeks its own chronological range with the same page filters.
            sql = format!(
                "SELECT json_extract(candidate.value, '$[0]'), json_extract(candidate.value, '$[1]'),
                        json_extract(candidate.value, '$[2]')
                   FROM json_each(?3) blocks CROSS JOIN json_each(?4) flags CROSS JOIN json_each((
                       SELECT json_group_array(json_array(created_at, local_seq, message_id))
                         FROM ({sql} AND b.shift = json_extract(blocks.value, '$[0]')
                                     AND b.bucket = json_extract(blocks.value, '$[1]')
                                     AND b.page_flags = flags.value
                               ORDER BY b.created_at {order}, b.local_seq {order}, b.message_id {order}
                               LIMIT ?)
                   )) candidate"
            );
            args.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        }
    }
    let read_positions = || -> rusqlite::Result<BTreeSet<MessagePosition>> {
        let mut statement = db.prepare_cached(&sql)?;
        let mut rows = statement.query(rusqlite::params_from_iter(args))?;
        let mut page = BTreeSet::new();
        while let Some(row) = rows.next()? {
            page.insert(MessagePosition {
                created_at: row.get(0)?,
                local_seq: number(row, 1)?,
                id: row.get(2)?,
            });
            if page.len() > limit {
                let _ = if newest {
                    page.pop_first()
                } else {
                    page.pop_last()
                };
            }
        }
        Ok(page)
    };
    let positions = read_positions()
        .map_err(|error| super::super::failed(db, "reading history positions", &error))?;
    let ids: Vec<_> = positions.iter().map(|pos| pos.id.as_str()).collect();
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

fn admitted_page_flags(filter: ConversationMessageFilter<'_>) -> String {
    let want_image = filter.attachments.has_image;
    let want_file = filter.attachments.has_file;
    let flags: Vec<_> = (0..8)
        .filter(|class| {
            (!filter.top_level_only || class & 4 != 0)
                && want_image.is_none_or(|want| want == (class & 1 != 0))
                && want_file.is_none_or(|want| want == (class & 2 != 0))
        })
        .collect();
    serde_json::to_string(&flags).expect("page flags serialize")
}

/// Count disjoint visibility buckets over the same indexed bounds as the page.
fn top_level_count(
    db: &Connection,
    scope: &str,
    conversation_id: &Id,
    filter: ConversationMessageFilter<'_>,
) -> Result<u64, EngineError> {
    let mut args = vec![
        text(scope),
        text(conversation_id.as_str()),
        text(&admitted_page_flags(filter)),
    ];
    let index = if filter.thread_id.is_some() {
        WIRE_BLOCK_THREAD_INDEX
    } else {
        WIRE_BLOCK_CONVERSATION_INDEX
    };
    let mut count = "SELECT count(*)".to_owned();
    filtered(&mut count, &mut args, filter, index, false)?;
    let shift = WIRE_BLOCK_SHIFTS[WIRE_BLOCK_SHIFTS.len() - 1];
    let last = i64::MAX >> shift;
    let sql = format!(
        "WITH RECURSIVE buckets(bucket) AS (
             VALUES(0) UNION ALL SELECT bucket + 1 FROM buckets WHERE bucket < {last}
         ), flags(value) AS (SELECT value FROM json_each(?3))
         SELECT coalesce(sum(({count} AND b.shift = {shift} AND b.bucket = buckets.bucket
                AND b.page_flags = flags.value)), 0) FROM buckets CROSS JOIN flags"
    );
    Ok(one(db, &sql, args, |row| number(row, 0))?.unwrap_or_default())
}

pub(super) fn count(
    db: &Connection,
    scope: &str,
    conversation_id: &Id,
    filter: ConversationMessageFilter<'_>,
) -> Result<u64, EngineError> {
    if let Some(sender) = filter
        .skip_sender
        .filter(|_| can_seek_catchup_sender(filter))
    {
        let mut args = vec![
            text(scope),
            text(conversation_id.as_str()),
            text(sender.as_str()),
        ];
        let (senders, window) = sender_window(filter, &mut args)?;
        let sql = format!(
            "{senders} SELECT coalesce(sum((SELECT count(*) {window})), 0)
               FROM senders WHERE senders.sender <> ?3"
        );
        return Ok(one(db, &sql, args, |row| number(row, 0))?.unwrap_or_default());
    }
    if filter.top_level_only {
        return top_level_count(db, scope, conversation_id, filter);
    }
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
