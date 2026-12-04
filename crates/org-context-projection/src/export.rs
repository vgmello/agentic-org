//! Conversation export (`TASK-391`, `ADR-0048`): the latest (or named) session of an agent,
//! rendered once per export snapshot by the runtime-neutral carry-over renderer and redacted with
//! the office's live secrets.

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use org_agent_runtime::carryover::render_carryover;
use org_agent_runtime::transcript::TranscriptParser;
use org_proto::conversation::{ConversationExportResult, MAX_CARRYOVER_PART_BYTES};
use org_proto::sessions::TranscriptFormat;

use super::discover::{discover_sessions, read_tail_utf8};
use super::{find_parser, format_from_id, select_session};

/// Most bytes read from the end of a transcript for an export (16 MiB).
const MAX_EXPORT_READ_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum number of rendered export snapshots retained simultaneously (at most 4 x 4 MiB).
const MAX_EXPORT_SNAPSHOTS: usize = 4;

/// Bounded cache of rendered export snapshots held between paged reads, oldest first, so a live
/// session writing new transcript lines cannot cause digest drift across parts (`TASK-433.1`).
#[derive(Debug, Default)]
pub struct ExportSnapshotCache {
    entries: Mutex<VecDeque<(String, Arc<RenderedConversation>)>>,
}

impl ExportSnapshotCache {
    /// Looks up a previously rendered snapshot for `(employee_id, digest)`.
    pub fn get(&self, employee_id: &str, digest: &str) -> Option<Arc<RenderedConversation>> {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(emp, doc)| emp == employee_id && doc.digest == digest)
            .map(|(_, doc)| Arc::clone(doc))
    }

    /// Refreshes or inserts `rendered` as the newest snapshot for `employee_id`, evicting the
    /// oldest cached snapshot when full.
    pub fn retain(&self, employee_id: &str, rendered: Arc<RenderedConversation>) {
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(emp, doc)| !(emp == employee_id && doc.digest == rendered.digest));
        if guard.len() == MAX_EXPORT_SNAPSHOTS {
            guard.pop_front();
        }
        guard.push_back((employee_id.to_owned(), rendered));
    }

    /// Removes a specific `(employee_id, digest)` snapshot if present.
    pub fn remove(&self, employee_id: &str, digest: &str) {
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(emp, doc)| !(emp == employee_id && doc.digest == digest));
    }
}

/// An agent's conversation rendered once for one export; every part is cut from it, so a
/// session still writing its transcript cannot change the document between parts.
#[derive(Debug)]
pub struct RenderedConversation {
    pub document: String,
    /// SHA-256 of `document`, lowercase hex.
    pub digest: String,
    pub turns: u32,
    pub dropped_turns: u32,
    pub format: TranscriptFormat,
}

/// Renders an agent's conversation within `budget` bytes, or `None` when the agent has no
/// readable transcript.
pub fn render_agent_conversation(
    private_home: &Path,
    runtimes: &[&dyn TranscriptParser],
    requested_session_id: Option<&str>,
    live_runtime_session_id: Option<&str>,
    budget: usize,
    active_secrets: &[&str],
) -> io::Result<Option<RenderedConversation>> {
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
    Ok(Some(RenderedConversation {
        digest: sha256_hex(carryover.text.as_bytes()),
        document: carryover.text,
        turns: carryover.turns,
        dropped_turns: carryover.dropped,
        format: format_from_id(&parsed.format_id),
    }))
}

impl RenderedConversation {
    /// The part starting at `offset`, which must be a part boundary.
    pub fn part(&self, offset: u64) -> io::Result<ConversationExportResult> {
        let doc = &self.document;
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
        Ok(ConversationExportResult {
            part: doc[start..end].to_owned(),
            bytes: doc.len() as u64,
            next_offset: (end < doc.len()).then_some(end as u64),
            digest: self.digest.clone(),
            turns: self.turns,
            dropped_turns: self.dropped_turns,
            format: self.format,
        })
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

#[cfg(test)]
mod snapshot_cache_tests {
    use super::*;

    fn rendered(digest: &str) -> Arc<RenderedConversation> {
        Arc::new(RenderedConversation {
            document: format!("doc-{digest}"),
            digest: digest.to_owned(),
            turns: 1,
            dropped_turns: 0,
            format: TranscriptFormat::Codex,
        })
    }

    #[test]
    fn snapshot_cache_retains_most_recent_four_and_scopes_by_employee() {
        let cache = ExportSnapshotCache::default();
        for i in 0..5 {
            cache.retain("emp-a", rendered(&format!("d{i}")));
        }
        assert!(cache.get("emp-a", "d0").is_none());
        for i in 1..5 {
            assert!(cache.get("emp-a", &format!("d{i}")).is_some());
        }
        assert!(cache.get("emp-b", "d4").is_none());
        cache.remove("emp-a", "d4");
        assert!(cache.get("emp-a", "d4").is_none());
    }
}
