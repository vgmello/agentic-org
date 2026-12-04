//! `msg watch`: zero-poll cursored push for external agents and operator CLIs (`TASK-333.69`).
//!
//! - `--once`: blocks on `msg.wait` (server-side `Notify`, zero polling) until the first new
//!   message arrives, coalesces additional messages arriving within `--coalesce-ms` (default 250ms,
//!   max 5000ms), and returns one JSON envelope with bounded inline bodies (`<= 4 KiB` UTF-8 +
//!   `truncated: bool`) so zero follow-up `msg read` call is needed for ordinary messages.
//! - Default (without `--once`): continuous NDJSON line stream (one escaped JSON object per line,
//!   flushed immediately — ideal for Claude Code Monitor and other background watchers), exiting 0
//!   on `BrokenPipe` and exiting 1 cleanly on lease expiry, revoke, logout, or office stop.

use std::io::{self, Write};
use std::time::{Duration, Instant};

use org_command::{Answer, Node, Refusal, Request};
use org_proto::msg::{Message, MsgWaitResult, MAX_WAIT_MS};
use org_proto::ErrorCode;
use serde_json::{Map, Value};

use crate::runtime::domain::CommandCue;
use crate::runtime::input::{decode_err, insert_opt, opt_bool, opt_str, opt_u64};
use crate::runtime::transport::OfficeTransport;

/// Default burst-coalescing window for `--once` (milliseconds).
pub const DEFAULT_COALESCE_MS: u64 = 250;
/// Maximum allowed `--coalesce-ms` window (milliseconds).
pub const MAX_COALESCE_MS: u64 = 5_000;
/// Maximum inline UTF-8 body bytes returned per watched message (`4 KiB`).
pub const MAX_INLINE_BODY_BYTES: usize = 4_096;
/// Server-side long-hold duration per `msg.wait` RPC (90s; server blocks on `Notify`).
const WATCH_HOLD_MS: u64 = 90_000;
/// Safety cap on messages collected in a single `--once` burst.
const MAX_BURST_ITEMS: usize = 100;

/// `Use when:` guidance of `msg watch`.
pub(super) const CUES: &[CommandCue] = &[(
    "msg",
    "watch",
    "receiving incoming messages without polling as an external agent or operator (continuous one-JSON-line-per-message stream by default, or `--once` for one coalesced burst).",
)];

/// Validated options for `msg watch` (shared between `--once` and continuous streaming).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchOptions {
    pub once: bool,
    pub coalesce_ms: u64,
    pub from: Option<String>,
    pub urgent_only: bool,
    pub after_seq: Option<u64>,
    pub max_items: usize,
    pub fields: Option<Vec<String>>,
}

/// Validates and extracts [`WatchOptions`] from a parsed `org-command` [`Request`].
pub(crate) fn parse_watch_options(request: &Request) -> Result<WatchOptions, Refusal> {
    let coalesce_ms = opt_u64(request, "coalesce_ms")?.unwrap_or(DEFAULT_COALESCE_MS);
    if coalesce_ms > MAX_COALESCE_MS {
        return Err(Refusal::new(
            ErrorCode::InvalidRequest,
            format!("--coalesce-ms must be at most {MAX_COALESCE_MS}."),
            "Pass --coalesce-ms between 0 and 5000 (default 250).",
        ));
    }
    let after_seq = opt_u64(request, "after_seq")?;
    let max_items = request
        .limit
        .map_or(MAX_BURST_ITEMS, |n| (n as usize).clamp(1, MAX_BURST_ITEMS));
    Ok(WatchOptions {
        once: opt_bool(request, "once").unwrap_or(false),
        coalesce_ms,
        from: opt_str(request, "from").map(str::to_owned),
        urgent_only: opt_bool(request, "urgent_only").unwrap_or(false),
        after_seq,
        max_items,
        fields: request.fields.clone(),
    })
}

/// Truncates `body` to at most `max_bytes` UTF-8 bytes on a valid character boundary, returning
/// `(slice, full_utf8_bytes, truncated)`.
pub(crate) fn truncate_utf8_bytes(body: &str, max_bytes: usize) -> (&str, usize, bool) {
    let total = body.len();
    if total <= max_bytes {
        return (body, total, false);
    }
    let mut end = max_bytes;
    while end > 0 && !body.is_char_boundary(end) {
        end -= 1;
    }
    (&body[..end], total, true)
}

/// Formats one [`Message`] into the `MSG_WATCH_ITEM_FIELDS` JSON object (with inline body bounded
/// to [`MAX_INLINE_BODY_BYTES`] UTF-8 bytes).
pub(crate) fn watch_item_value(msg: Message) -> Value {
    let (snippet, body_bytes, truncated) = truncate_utf8_bytes(&msg.body, MAX_INLINE_BODY_BYTES);
    let mut obj = Map::new();
    obj.insert("id".into(), Value::String(msg.header.id));
    obj.insert("thread_id".into(), Value::String(msg.header.thread_id));
    insert_opt(&mut obj, "reply_to", msg.header.reply_to.as_deref());
    obj.insert(
        "from_member_id".into(),
        Value::String(msg.header.from_member_id),
    );
    obj.insert(
        "from_display_name".into(),
        Value::String(msg.header.from_display_name),
    );
    obj.insert("kind".into(), Value::String(msg.header.kind));
    obj.insert(
        "priority".into(),
        serde_json::to_value(msg.header.priority).unwrap_or(Value::String("normal".into())),
    );
    obj.insert("urgent".into(), Value::Bool(msg.header.urgent));
    insert_opt(&mut obj, "subject", msg.header.subject.as_deref());
    obj.insert("body".into(), Value::String(snippet.to_owned()));
    obj.insert("body_bytes".into(), Value::from(body_bytes as u64));
    obj.insert("truncated".into(), Value::Bool(truncated));
    obj.insert("local_seq".into(), Value::from(msg.header.local_seq));
    obj.insert("created_at".into(), Value::String(msg.header.created_at));
    Value::Object(obj)
}

fn project_fields(item: Value, fields: Option<&[String]>) -> Value {
    let Some(wanted) = fields else {
        return item;
    };
    let Value::Object(mut map) = item else {
        return item;
    };
    map.retain(|k, _| wanted.iter().any(|w| w == k));
    Value::Object(map)
}

fn wait_one<T: OfficeTransport + ?Sized>(
    transport: &mut T,
    timeout_ms: u64,
    from: Option<&str>,
    urgent_only: bool,
    after_seq: Option<u64>,
) -> Result<Option<Message>, Refusal> {
    let clamped_ms = timeout_ms.min(MAX_WAIT_MS);
    let mut params = Map::new();
    params.insert("timeout_ms".into(), Value::from(clamped_ms));
    insert_opt(&mut params, "from", from);
    if urgent_only {
        params.insert("urgent_only".into(), Value::Bool(true));
    }
    if let Some(seq) = after_seq {
        params.insert("after_seq".into(), Value::from(seq));
    }
    let timeout = Duration::from_millis(clamped_ms) + org_client::DEFAULT_TIMEOUT;
    let raw = transport.call_method_with_timeout("msg.wait", Value::Object(params), timeout)?;
    let res: MsgWaitResult = serde_json::from_value(raw).map_err(|_| decode_err("msg.wait"))?;
    Ok(res.message)
}

fn advance_cursor(cursor: &mut Option<u64>, seq: u64) {
    *cursor = Some(cursor.map_or(seq, |prev| prev.max(seq)));
}

/// Runs `msg watch --once` through the standard `org-command` table: waits for the first matching
/// message (zero polling), coalesces additional messages arriving within `coalesce_ms`, and returns
/// one JSON array envelope.
pub(super) fn read_msg_watch<T: OfficeTransport + ?Sized>(
    transport: &mut T,
    request: &Request,
) -> Result<Answer, Refusal> {
    let opts = parse_watch_options(request)?;
    if !opts.once {
        return Err(Refusal::new(
            ErrorCode::InvalidRequest,
            "Continuous `msg watch` streams unbounded lines and cannot run inside a single-envelope call.",
            "Pass `--once` for one coalesced JSON envelope, or run `agent-os msg watch` directly.",
        ));
    }
    let items = collect_once_burst(transport, &opts, WATCH_HOLD_MS)?;
    Ok(Answer::completed(Value::Array(items)))
}

pub(crate) fn collect_once_burst<T: OfficeTransport + ?Sized>(
    transport: &mut T,
    opts: &WatchOptions,
    hold_ms: u64,
) -> Result<Vec<Value>, Refusal> {
    let mut cursor = Some(opts.after_seq.unwrap_or(0));
    let first = loop {
        if let Some(msg) = wait_one(
            transport,
            hold_ms,
            opts.from.as_deref(),
            opts.urgent_only,
            cursor,
        )? {
            break msg;
        }
    };
    advance_cursor(&mut cursor, first.header.local_seq);
    let mut items = vec![watch_item_value(first)];
    if opts.coalesce_ms == 0 || items.len() >= opts.max_items {
        return Ok(items);
    }
    let deadline = Instant::now() + Duration::from_millis(opts.coalesce_ms);
    while items.len() < opts.max_items {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let rem_ms = u64::try_from(remaining.as_millis()).unwrap_or(0);
        if rem_ms == 0 {
            break;
        }
        match wait_one(
            transport,
            rem_ms,
            opts.from.as_deref(),
            opts.urgent_only,
            cursor,
        ) {
            Ok(Some(msg)) => {
                advance_cursor(&mut cursor, msg.header.local_seq);
                items.push(watch_item_value(msg));
            }
            Ok(None) => break,
            Err(refusal) => return Err(refusal),
        }
    }
    Ok(items)
}

/// Runs continuous `msg watch` line-stream mode over `transport`, writing one escaped JSON line per
/// incoming message to `writer` and flushing immediately.
///
/// Exits `0` when the downstream reader closes stdout (`BrokenPipe`), and emits one escaped failure
/// envelope and exits `1` on lease expiry, revoke, logout, office stop, or transport refusal.
pub(crate) fn stream_msg_watch<W: Write, T: OfficeTransport + ?Sized>(
    opts: &WatchOptions,
    writer: &mut W,
    transport: &mut T,
) -> u8 {
    stream_msg_watch_with_hold(opts, WATCH_HOLD_MS, writer, transport)
}

pub(crate) fn stream_msg_watch_with_hold<W: Write, T: OfficeTransport + ?Sized>(
    opts: &WatchOptions,
    hold_ms: u64,
    writer: &mut W,
    transport: &mut T,
) -> u8 {
    let mut cursor = Some(opts.after_seq.unwrap_or(0));
    loop {
        match wait_one(
            transport,
            hold_ms,
            opts.from.as_deref(),
            opts.urgent_only,
            cursor,
        ) {
            Ok(Some(msg)) => {
                advance_cursor(&mut cursor, msg.header.local_seq);
                let item = project_fields(watch_item_value(msg), opts.fields.as_deref());
                let line = Node::from_value(&item).to_json();
                match write_line(writer, &line) {
                    WriteOutcome::Ok => {}
                    WriteOutcome::BrokenPipe => return 0,
                    WriteOutcome::IoError => return 1,
                }
            }
            Ok(None) => {}
            Err(refusal) => {
                let line = org_command::failure_envelope_json(&refusal, false);
                return match write_line(writer, &line) {
                    WriteOutcome::BrokenPipe => 0,
                    _ => 1,
                };
            }
        }
    }
}

enum WriteOutcome {
    Ok,
    BrokenPipe,
    IoError,
}

fn write_line<W: Write>(writer: &mut W, line: &str) -> WriteOutcome {
    match writer
        .write_all(line.as_bytes())
        .and_then(|()| writer.write_all(b"\n"))
        .and_then(|()| writer.flush())
    {
        Ok(()) => WriteOutcome::Ok,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => WriteOutcome::BrokenPipe,
        Err(_) => WriteOutcome::IoError,
    }
}
