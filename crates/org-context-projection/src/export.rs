//! Conversation export (`TASK-391`, `ADR-0048`): the latest (or named) session of an agent,
//! rendered once per export snapshot by the runtime-neutral carry-over renderer and redacted with
//! the office's live secrets.

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use org_agent_runtime::carryover::{
    project_transcript, ContextProjectionDelta, ContextProjectionPacket, ProjectionBuildRequest,
    ProjectionMode,
};
use org_agent_runtime::transcript::TranscriptParser;
use org_proto::conversation::{ConversationExportResult, MAX_CARRYOVER_PART_BYTES};
use org_proto::sessions::TranscriptFormat;
use org_redact::sanitize::sanitize_untrusted_body;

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
    pub packet: ContextProjectionPacket,
    pub document: String,
    /// SHA-256 of `document`, lowercase hex.
    pub digest: String,
    pub turns: u32,
    pub dropped_turns: u32,
    pub format: TranscriptFormat,
}

/// Projects an agent's persisted transcript deterministically into a signed
/// [`ContextProjectionPacket`] v1 within `budget` bytes with zero LLM calls (`ADR-0048`).
#[expect(
    clippy::too_many_arguments,
    reason = "projection export coordinates home, parsers, target session, mode, objective, delta, budget, and live secrets"
)]
pub fn export_context_projection(
    private_home: &Path,
    runtimes: &[&dyn TranscriptParser],
    requested_session_id: Option<&str>,
    live_runtime_session_id: Option<&str>,
    projection_mode: ProjectionMode,
    objective: &str,
    delta: Option<ContextProjectionDelta>,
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
    let redact = |text: &str| {
        sanitize_untrusted_body(&crate::redact::redact_text(text, active_secrets), budget)
    };
    let req = ProjectionBuildRequest {
        source_runtime: target.format_id,
        source_session_id: Some(target.session_id.as_str()),
        projection_mode,
        objective,
        delta,
        budget,
    };
    let projected = project_transcript(&parsed, parser, &req, &redact, &sha256_hex);
    if projected.packet.is_empty() {
        return Ok(None);
    }
    Ok(Some(RenderedConversation {
        digest: sha256_hex(projected.document.as_bytes()),
        packet: projected.packet,
        document: projected.document,
        turns: projected.turns,
        dropped_turns: projected.dropped,
        format: format_from_id(&parsed.format_id),
    }))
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
    export_context_projection(
        private_home,
        runtimes,
        requested_session_id,
        live_runtime_session_id,
        ProjectionMode::ManualImport,
        "",
        None,
        budget,
        active_secrets,
    )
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

pub fn sha256_hex(bytes: &[u8]) -> String {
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
        let document = format!("doc-{digest}");
        let packet = ContextProjectionPacket::from_manual_document(document.clone(), &sha256_hex);
        Arc::new(RenderedConversation {
            packet,
            document,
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

    #[test]
    fn export_context_projection_strips_tools_and_thinking_redacts_secrets_and_signs_packet() {
        struct MockParser;
        impl TranscriptParser for MockParser {
            fn format_id(&self) -> &'static str {
                "codex"
            }
            fn discovery_layout(&self) -> org_agent_runtime::transcript::TranscriptDiscoveryLayout {
                org_agent_runtime::transcript::TranscriptDiscoveryLayout::RecursiveJsonl {
                    search_roots: &[".codex/sessions"],
                    skip_parent_dir: None,
                    subagents_subdir: None,
                    subagent_stem_prefix: None,
                }
            }
            fn parse(&self, _raw: &str) -> org_agent_runtime::transcript::ParsedTranscript {
                use org_agent_runtime::transcript::{base_entry, TranscriptEntryKind};
                org_agent_runtime::transcript::ParsedTranscript {
                    format_id: "codex".into(),
                    entries: vec![
                        base_entry(
                            "u1".into(),
                            1,
                            TranscriptEntryKind::UserMessage,
                            None,
                            Some("user"),
                            Some("Deploy with token sk-live-secret-9999 please".into()),
                        ),
                        base_entry(
                            "t1".into(),
                            2,
                            TranscriptEntryKind::ToolCall,
                            Some("Bash".into()),
                            Some("assistant"),
                            Some("TOOL_CALL_PAYLOAD".into()),
                        ),
                        base_entry(
                            "to1".into(),
                            3,
                            TranscriptEntryKind::ToolResult,
                            Some("Bash".into()),
                            Some("tool"),
                            Some("TOOL_RESULT_PAYLOAD".into()),
                        ),
                        base_entry(
                            "th1".into(),
                            4,
                            TranscriptEntryKind::Thinking,
                            None,
                            Some("assistant"),
                            Some("INTERNAL_THINKING_PAYLOAD".into()),
                        ),
                        base_entry(
                            "a1".into(),
                            5,
                            TranscriptEntryKind::AssistantMessage,
                            None,
                            Some("assistant"),
                            Some("Done with token sk-live-secret-9999".into()),
                        ),
                    ],
                    files: Vec::new(),
                    usage: Default::default(),
                }
            }
        }

        let home = tempfile::tempdir().unwrap();
        let sessions_dir = home.path().join(".codex/sessions");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        std::fs::write(sessions_dir.join("sess-cross-1.jsonl"), "{}\n").unwrap();

        let parser = MockParser;
        let rendered = export_context_projection(
            home.path(),
            &[&parser],
            Some("sess-cross-1"),
            Some("sess-cross-1"),
            ProjectionMode::CrossHarnessSwitch,
            "Continue task on target harness",
            Some(ContextProjectionDelta {
                summary: "delta-note".into(),
                provenance: "airlock:ev-1".into(),
            }),
            64 * 1024,
            &["sk-live-secret-9999"],
        )
        .unwrap()
        .expect("projection must be exported");

        assert!(rendered.packet.validate(&sha256_hex).is_ok());
        assert_eq!(rendered.packet.source_runtime, "codex");
        assert_eq!(
            rendered.packet.source_session_id.as_deref(),
            Some("sess-cross-1")
        );
        assert_eq!(
            rendered.packet.projection_mode,
            ProjectionMode::CrossHarnessSwitch
        );
        assert_eq!(rendered.turns, 2);
        assert!(!rendered.document.contains("sk-live-secret-9999"));
        assert!(!rendered.document.contains("TOOL_CALL_PAYLOAD"));
        assert!(!rendered.document.contains("TOOL_RESULT_PAYLOAD"));
        assert!(!rendered.document.contains("INTERNAL_THINKING_PAYLOAD"));
        assert!(rendered.document.contains("Deploy with token"));
        assert!(rendered.document.contains("Done with token"));
        assert!(rendered.document.contains("delta-note"));
    }
}
