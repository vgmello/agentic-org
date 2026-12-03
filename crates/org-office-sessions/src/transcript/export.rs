//! Conversation export (`TASK-391`): the latest (or named) session of an agent, rendered by
//! the runtime-neutral carry-over renderer and redacted with the office's live secrets.

use std::io;
use std::path::Path;

use org_agent_runtime::carryover::render_carryover;
use org_proto::conversation::{ConversationExportResult, MAX_CARRYOVER_PART_BYTES};

use crate::runtime_registry::RuntimeRegistry;

use super::discover::{discover_sessions, read_tail_utf8};
use super::{find_parser, format_from_id, select_session};

/// Most bytes read from the end of a transcript for an export (16 MiB).
const MAX_EXPORT_READ_BYTES: u64 = 16 * 1024 * 1024;

/// Renders an agent's conversation within `budget` bytes and returns its part at `offset`, or
/// `None` when the agent has no readable transcript.
pub fn export_agent_conversation(
    private_home: &Path,
    runtimes: &RuntimeRegistry,
    requested_session_id: Option<&str>,
    live_runtime_session_id: Option<&str>,
    budget: usize,
    offset: u64,
    active_secrets: &[&str],
) -> io::Result<Option<ConversationExportResult>> {
    let Ok(canon_home) = private_home.canonicalize() else {
        return Ok(None);
    };
    let mut discovered = discover_sessions(&canon_home, runtimes);
    discovered.sort_by_key(|a| std::cmp::Reverse(a.modified_ms));
    let Some(target) = select_session(&discovered, requested_session_id, live_runtime_session_id)
    else {
        return Ok(None);
    };
    let Some(parser) = find_parser(runtimes, target.format_id) else {
        return Ok(None);
    };
    let raw = read_tail_utf8(&target.path, &canon_home, MAX_EXPORT_READ_BYTES)?;
    let parsed = parser.parse(&raw);
    let redact = |text: &str| crate::redact::redact_text(text, active_secrets);
    let carryover = render_carryover(&parsed, parser, budget, &redact);
    let doc = carryover.text;
    let digest = ring::digest::digest(&ring::digest::SHA256, doc.as_bytes());
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    if start > doc.len() || !doc.is_char_boundary(start) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "offset is not a part boundary",
        ));
    }
    let mut end = (start + MAX_CARRYOVER_PART_BYTES).min(doc.len());
    while !doc.is_char_boundary(end) {
        end -= 1;
    }
    Ok(Some(ConversationExportResult {
        part: doc[start..end].to_owned(),
        bytes: doc.len() as u64,
        next_offset: (end < doc.len()).then_some(end as u64),
        digest: hex(digest.as_ref()),
        turns: carryover.turns,
        dropped_turns: carryover.dropped,
        format: format_from_id(&parsed.format_id),
    }))
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
