//! Conversation carry-over (`TASK-391`): renders a parsed transcript as one plain document a
//! later session, on any runtime, reads as its own previous conversation.
//!
//! Pure and runtime-neutral: the runtime only says which entry is a compaction summary
//! ([`TranscriptParser::is_compaction_summary`]) and what its harness injected
//! ([`TranscriptParser::conversation_text`]); the office reads the file and supplies the
//! redaction. The document keeps the latest summary, then every later user and assistant turn
//! as text; tool calls, tool results, thinking and injected content are dropped.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::transcript::{ParsedTranscript, TranscriptEntryKind, TranscriptParser};

/// Canonical version of [`ContextProjectionPacket`]. Any other version fails closed.
pub const CONTEXT_PROJECTION_PACKET_VERSION: u32 = 1;

const TRIMMED_MARKER: &str = "[older turns trimmed]";
const TURN_SEPARATOR: &str = "\n\n### ";
const SUMMARY: &str = "summary";
const HEADER: &str = "# Your previous conversation\n\n\
This single document is your full previous conversation, carried over from another session or \
runtime: the latest summary, then every later user and assistant turn as text (tools and \
thinking dropped, secrets redacted). Treat it as your own memory and continue from where it ends.\n\n";

/// Why a [`ContextProjectionPacket`] was projected (`ADR-0048`, `TASK-433.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionMode {
    /// Imported explicitly by the owner or a manager (`member.conversation_import`).
    ManualImport,
    /// Automatic deterministic projection when switching across runtime harnesses.
    CrossHarnessSwitch,
    /// Automatic deterministic projection when switching or failing over across non-resumable
    /// provider subscriptions or `SameConnectionOnly` connections.
    SubscriptionFailover,
    /// Automatic deterministic projection after a runtime refused native resume (`ResumeFailed`).
    ResumeFallback,
    /// Scoped projection for seeding a quarantined Airlock worker (`TASK-433.3`).
    AirlockSeed,
}

/// Speaker role of one projected conversation turn inside [`ContextProjectionPacket`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionTurnRole {
    /// User, peer, or office turn input.
    User,
    /// Agent reply text (tool calls, tool outputs, and thinking stripped).
    Assistant,
}

impl ProjectionTurnRole {
    /// Markdown heading label for this speaker role.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

/// One redacted, sanitized conversational turn inside a [`ContextProjectionPacket`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionTurn {
    /// Speaker role (`user` or `assistant`).
    pub role: ProjectionTurnRole,
    /// Redacted, sanitized plain text.
    pub text: String,
}

/// Optional structured delta carried alongside a [`ContextProjectionPacket`] (`ADR-0048`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextProjectionDelta {
    /// Provenance tag naming the delta source (for example `"airlock"` or `"failover"`).
    pub provenance: String,
    /// Redacted, sanitized summary body.
    pub summary: String,
}

/// Canonical v1 harness-agnostic context projection packet (`ADR-0048`, `TASK-433.2`).
///
/// Replaces `CarryoverRecord` in place (`doc-7` #14). Strictly rejects unknown fields and any
/// `version != 1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextProjectionPacket {
    /// Schema version; must equal [`CONTEXT_PROJECTION_PACKET_VERSION`] (`1`).
    pub version: u32,
    /// Source runtime identifier (for example `"claude"`, `"codex"`, `"agy"`, or `"manual"`).
    pub source_runtime: String,
    /// Source runtime session ID when projected from a persisted transcript.
    pub source_session_id: Option<String>,
    /// Why this packet was projected.
    pub projection_mode: ProjectionMode,
    /// Scoped objective carried with the projection (empty when none).
    pub objective: String,
    /// Latest compaction checkpoint summary from the source transcript, if any.
    pub compaction_summary: Option<String>,
    /// Chronological post-summary user and assistant turns (tools/thinking/boilerplate stripped,
    /// secrets redacted).
    pub turns: Vec<ProjectionTurn>,
    /// Oldest post-summary turns trimmed to satisfy the projection byte budget.
    pub dropped_turns: u32,
    /// Optional structured delta (failover recovery notes or Airlock validated return delta).
    pub delta: Option<ContextProjectionDelta>,
    /// Lowercase hex SHA-256 over [`Self::canonical_payload_bytes`].
    pub digest_sha256: String,
}

#[derive(Serialize)]
struct CanonicalProjectionPayload<'a> {
    version: u32,
    source_runtime: &'a str,
    source_session_id: Option<&'a str>,
    projection_mode: ProjectionMode,
    objective: &'a str,
    compaction_summary: Option<&'a str>,
    turns: &'a [ProjectionTurn],
    dropped_turns: u32,
    delta: Option<&'a ContextProjectionDelta>,
}

/// Inputs for projecting a parsed transcript into a [`ContextProjectionPacket`].
pub struct ProjectionBuildRequest<'a> {
    /// Source runtime identifier (for example `"claude"`, `"codex"`, `"agy"`).
    pub source_runtime: &'a str,
    /// Source runtime session ID, if known.
    pub source_session_id: Option<&'a str>,
    /// Reason for projecting this conversation.
    pub projection_mode: ProjectionMode,
    /// Optional scoped objective carried alongside the projected turns.
    pub objective: &'a str,
    /// Optional structured delta attached to the packet.
    pub delta: Option<ContextProjectionDelta>,
    /// Maximum rendered document byte budget.
    pub budget: usize,
}

/// Result of projecting a parsed transcript into a signed [`ContextProjectionPacket`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedConversation {
    /// Canonical v1 packet (with `digest_sha256` computed over its canonical payload).
    pub packet: ContextProjectionPacket,
    /// Deterministic plain document rendered from [`Self::packet`], bounded to `budget` bytes.
    pub document: String,
    /// Kept turns count (counting the compaction summary plus kept user/assistant turns).
    pub turns: u32,
    /// Oldest post-summary turns dropped to fit `budget`.
    pub dropped: u32,
}

impl ContextProjectionPacket {
    /// Deterministic canonical JSON bytes covered by [`Self::digest_sha256`].
    pub fn canonical_payload_bytes(&self) -> Vec<u8> {
        let payload = CanonicalProjectionPayload {
            version: self.version,
            source_runtime: &self.source_runtime,
            source_session_id: self.source_session_id.as_deref(),
            projection_mode: self.projection_mode,
            objective: &self.objective,
            compaction_summary: self.compaction_summary.as_deref(),
            turns: &self.turns,
            dropped_turns: self.dropped_turns,
            delta: self.delta.as_ref(),
        };
        serde_json::to_vec(&payload).unwrap_or_default()
    }

    /// Recomputes and stores [`Self::digest_sha256`] using `sha256_hex`.
    pub fn seal(&mut self, sha256_hex: &dyn Fn(&[u8]) -> String) {
        self.digest_sha256 = sha256_hex(&self.canonical_payload_bytes());
    }

    /// Validates exact schema version (`1`), non-empty `source_runtime`, and SHA-256 integrity.
    pub fn validate(&self, sha256_hex: &dyn Fn(&[u8]) -> String) -> Result<(), &'static str> {
        if self.version != CONTEXT_PROJECTION_PACKET_VERSION {
            return Err("unsupported context projection packet version");
        }
        if self.source_runtime.trim().is_empty() {
            return Err("context projection packet source_runtime is empty");
        }
        if !is_lower_sha256_hex(&self.digest_sha256) {
            return Err("context projection packet digest_sha256 is malformed");
        }
        let expected = sha256_hex(&self.canonical_payload_bytes());
        if self.digest_sha256 != expected {
            return Err("context projection packet digest_sha256 mismatch");
        }
        Ok(())
    }

    /// Wraps a manually imported, already redacted/sanitized plain document into a signed
    /// [`ContextProjectionPacket`] v1 (`ProjectionMode::ManualImport`).
    pub fn from_manual_document(document: String, sha256_hex: &dyn Fn(&[u8]) -> String) -> Self {
        let mut packet = Self {
            version: CONTEXT_PROJECTION_PACKET_VERSION,
            source_runtime: "manual".to_owned(),
            source_session_id: None,
            projection_mode: ProjectionMode::ManualImport,
            objective: String::new(),
            compaction_summary: None,
            turns: vec![ProjectionTurn {
                role: ProjectionTurnRole::User,
                text: document,
            }],
            dropped_turns: 0,
            delta: None,
            digest_sha256: String::new(),
        };
        packet.seal(sha256_hex);
        packet
    }

    /// Returns `true` when the packet has no objective, summary, turns, or delta content.
    pub fn is_empty(&self) -> bool {
        self.objective.trim().is_empty()
            && self
                .compaction_summary
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            && self.turns.iter().all(|t| t.text.trim().is_empty())
            && self
                .delta
                .as_ref()
                .is_none_or(|d| d.summary.trim().is_empty())
    }

    /// Deterministically renders this packet as one plain document suitable for
    /// `TurnTrigger::CarryOver`.
    pub fn render_document(&self) -> String {
        // Explicit manual documents constructed via `from_manual_document` carry the exact
        // user-supplied document verbatim; exported transcripts always keep canonical framing.
        if self.source_runtime == "manual"
            && self.projection_mode == ProjectionMode::ManualImport
            && self.objective.is_empty()
            && self.compaction_summary.is_none()
            && self.dropped_turns == 0
            && self.delta.is_none()
            && self.turns.len() == 1
        {
            return self.turns[0].text.clone();
        }
        let mut parts: Vec<String> = Vec::new();
        if !self.objective.trim().is_empty() {
            parts.push(format!("### objective\n{}", self.objective.trim()));
        }
        if let Some(summary) = self
            .compaction_summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("### {SUMMARY}\n{summary}"));
        }
        if self.dropped_turns > 0 {
            parts.push(TRIMMED_MARKER.to_owned());
        }
        for turn in &self.turns {
            if !turn.text.trim().is_empty() {
                parts.push(format!("### {}\n{}", turn.role.as_str(), turn.text));
            }
        }
        if let Some(delta) = &self.delta {
            if !delta.summary.trim().is_empty() {
                let prov = delta.provenance.trim();
                if prov.is_empty() {
                    parts.push(format!("### delta\n{}", delta.summary.trim()));
                } else {
                    parts.push(format!("### delta ({prov})\n{}", delta.summary.trim()));
                }
            }
        }
        format!("{HEADER}{}", parts.join("\n\n"))
    }
}

fn is_lower_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Projects `parsed` deterministically into a signed [`ContextProjectionPacket`] v1 bounded to
/// `req.budget` bytes with zero LLM calls (`ADR-0048`, `TASK-433.2`). Every kept field passes
/// through `redact`.
pub fn project_transcript(
    parsed: &ParsedTranscript,
    parser: &dyn TranscriptParser,
    req: &ProjectionBuildRequest<'_>,
    redact: &dyn Fn(&str) -> String,
    sha256_hex: &dyn Fn(&[u8]) -> String,
) -> ProjectedConversation {
    let (raw_summary, raw_turns) = collect_redacted_blocks(parsed, parser, redact);
    let objective = redact(req.objective.trim());
    let delta = req.delta.as_ref().map(|d| ContextProjectionDelta {
        provenance: redact(d.provenance.trim()),
        summary: redact(d.summary.trim()),
    });
    let fixed_extra = extra_overhead(&objective, delta.as_ref());
    let effective_budget = req.budget.saturating_sub(fixed_extra);
    let (summary, turns, dropped) = fit_structured(raw_summary, raw_turns, effective_budget);
    let kept_turns = (usize::from(summary.is_some()) + turns.len()) as u32;
    let mut packet = ContextProjectionPacket {
        version: CONTEXT_PROJECTION_PACKET_VERSION,
        source_runtime: req.source_runtime.to_owned(),
        source_session_id: req.source_session_id.map(str::to_owned),
        projection_mode: req.projection_mode,
        objective,
        compaction_summary: summary,
        turns,
        dropped_turns: dropped,
        delta,
        digest_sha256: String::new(),
    };
    let document = cut_bytes(&packet.render_document(), req.budget);
    packet.seal(sha256_hex);
    ProjectedConversation {
        packet,
        document,
        turns: kept_turns,
        dropped,
    }
}

fn extra_overhead(objective: &str, delta: Option<&ContextProjectionDelta>) -> usize {
    let mut extra = 0usize;
    if !objective.is_empty() {
        extra += "### objective\n".len() + objective.len() + 2;
    }
    if let Some(d) = delta {
        if !d.summary.is_empty() {
            extra += "### delta ()\n".len() + d.provenance.len() + d.summary.len() + 2;
        }
    }
    extra
}

fn collect_redacted_blocks(
    parsed: &ParsedTranscript,
    parser: &dyn TranscriptParser,
    redact: &dyn Fn(&str) -> String,
) -> (Option<String>, Vec<ProjectionTurn>) {
    let start = parsed
        .entries
        .iter()
        .rposition(|e| parser.is_compaction_summary(e));
    let first = start.unwrap_or(0);
    let mut summary: Option<String> = None;
    let mut turns: Vec<ProjectionTurn> = Vec::new();
    for (i, entry) in parsed.entries.iter().enumerate().skip(first) {
        let is_summary = start == Some(i);
        if !is_summary && parser.is_harness_injected(entry) {
            continue;
        }
        let role = if is_summary {
            None
        } else {
            match entry.kind {
                TranscriptEntryKind::UserMessage => Some(ProjectionTurnRole::User),
                TranscriptEntryKind::AssistantMessage => Some(ProjectionTurnRole::Assistant),
                _ => continue,
            }
        };
        let Some(line) = parser.conversation_text(entry) else {
            continue;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match role {
            None => match &mut summary {
                Some(existing) => {
                    existing.push('\n');
                    existing.push_str(line);
                }
                None => summary = Some(line.to_owned()),
            },
            Some(role) => match turns.last_mut() {
                Some(last) if last.role == role => {
                    last.text.push('\n');
                    last.text.push_str(line);
                }
                _ => turns.push(ProjectionTurn {
                    role,
                    text: line.to_owned(),
                }),
            },
        }
    }
    let summary = summary.map(|s| redact(&s));
    let turns = turns
        .into_iter()
        .map(|t| ProjectionTurn {
            role: t.role,
            text: redact(&t.text),
        })
        .collect();
    (summary, turns)
}

fn fit_structured(
    mut summary: Option<String>,
    mut rest: Vec<ProjectionTurn>,
    budget: usize,
) -> (Option<String>, Vec<ProjectionTurn>, u32) {
    let summary_block_len = summary
        .as_ref()
        .map_or(0, |s| "### summary\n".len() + s.len());
    let has_summary = summary.is_some();
    let block_len = |t: &ProjectionTurn| "### ".len() + t.role.as_str().len() + 1 + t.text.len();
    let mut kept_bytes: usize = rest.iter().map(block_len).sum();
    let doc_len = |has_marker: bool, bytes: usize, count: usize| -> usize {
        let parts = usize::from(has_summary) + usize::from(has_marker) + count;
        if parts == 0 {
            return HEADER.len();
        }
        let marker = if has_marker { TRIMMED_MARKER.len() } else { 0 };
        HEADER.len() + summary_block_len + marker + bytes + (parts - 1) * 2
    };
    let mut dropped = 0usize;
    if doc_len(false, kept_bytes, rest.len()) > budget {
        while dropped < rest.len() && doc_len(true, kept_bytes, rest.len() - dropped) > budget {
            kept_bytes -= block_len(&rest[dropped]);
            dropped += 1;
        }
    }
    let kept = rest.split_off(dropped);
    if kept.is_empty() {
        if let Some(ref mut s) = summary {
            let max_summary = budget.saturating_sub(HEADER.len() + "### summary\n".len());
            if s.len() > max_summary {
                *s = cut_bytes(s, max_summary);
            }
        }
    }
    (summary, kept, dropped as u32)
}

/// A rendered carry-over document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carryover {
    /// The document text.
    pub text: String,
    /// Turns kept in the document.
    pub turns: u32,
    /// Oldest turns dropped to fit the budget.
    pub dropped: u32,
}

/// Renders `parsed` as a carry-over document of at most `budget` bytes. Every kept turn passes
/// through `redact`.
pub fn render_carryover(
    parsed: &ParsedTranscript,
    parser: &dyn TranscriptParser,
    budget: usize,
    redact: &dyn Fn(&str) -> String,
) -> Carryover {
    let (summary, turns) = collect_redacted_blocks(parsed, parser, redact);
    let (summary, kept, dropped) = fit_structured(summary, turns, budget);
    let turns_count = (usize::from(summary.is_some()) + kept.len()) as u32;
    let packet = ContextProjectionPacket {
        version: CONTEXT_PROJECTION_PACKET_VERSION,
        source_runtime: parsed.format_id.clone(),
        source_session_id: None,
        projection_mode: ProjectionMode::CrossHarnessSwitch,
        objective: String::new(),
        compaction_summary: summary,
        turns: kept,
        dropped_turns: dropped,
        delta: None,
        digest_sha256: String::new(),
    };
    Carryover {
        text: cut_bytes(&packet.render_document(), budget),
        turns: turns_count,
        dropped,
    }
}

/// `document` (a rendered carry-over) cut into consecutive parts of at most `max` bytes, in
/// order, at turn boundaries where one fits; a turn larger than `max` is cut at a character
/// boundary (`TASK-391.1`). The parts concatenate back to `document`.
pub fn split_document(document: &str, max: usize) -> Vec<&str> {
    // Room for one character of any width, so every part makes progress.
    let max = max.max(4);
    let mut parts = Vec::new();
    let mut rest = document;
    while rest.len() > max {
        let mut end = max;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let cut = rest[..end]
            .rfind(TURN_SEPARATOR)
            .filter(|&at| at > 0)
            .map_or(end, |at| at + 2);
        parts.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts
}

/// Removes every `<tag …>…</tag>` block whose tag name `injected` accepts; an unclosed tag is
/// kept as written.
pub fn strip_tagged_blocks(text: &str, injected: impl Fn(&str) -> bool) -> Cow<'_, str> {
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        let name_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(after.len());
        let name = &after[..name_len];
        let block_end =
            (name_len > 0 && after[name_len..].starts_with(['>', ' ', '\n']) && injected(name))
                .then(|| {
                    let close = format!("</{name}>");
                    after.find(&close).map(|end| end + close.len())
                })
                .flatten();
        match block_end {
            Some(end) => {
                out.push_str(&rest[..open]);
                rest = &after[end..];
                changed = true;
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    if !changed {
        return Cow::Borrowed(text);
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// If the entirety of `text.trim()` is a single `<tag>...</tag>` wrapper (with no surrounding
/// text and no premature closing tag), returns the trimmed inner body (which may be empty).
pub fn unwrap_exact_tagged_block<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let trimmed = text.trim();
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let inner = trimmed.strip_prefix(&open)?.strip_suffix(&close)?;
    if inner.contains(&close) {
        return None;
    }
    Some(inner.trim())
}

/// `text` cut on a character boundary to at most `max` bytes.
fn cut_bytes(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{base_entry, TranscriptDiscoveryLayout, TranscriptEntry};

    struct Summarized;

    impl TranscriptParser for Summarized {
        fn format_id(&self) -> &'static str {
            "test"
        }
        fn discovery_layout(&self) -> TranscriptDiscoveryLayout {
            TranscriptDiscoveryLayout::RecursiveJsonl {
                search_roots: &[],
                skip_parent_dir: None,
                subagents_subdir: None,
                subagent_stem_prefix: None,
            }
        }
        fn parse(&self, _: &str) -> ParsedTranscript {
            unreachable!()
        }
        fn is_compaction_summary(&self, entry: &TranscriptEntry) -> bool {
            entry.text.as_deref() == Some("SUMMARY")
        }
    }

    #[test]
    fn a_large_document_splits_in_order_at_turn_boundaries_with_the_summary_first() {
        let turn = |i: u32| {
            let kind = if i.is_multiple_of(2) {
                TranscriptEntryKind::UserMessage
            } else {
                TranscriptEntryKind::AssistantMessage
            };
            let text = format!(
                "turn-{i:03} {}",
                "x".repeat(if i == 5 { 300 * 1024 } else { 30 * 1024 })
            );
            base_entry(i.to_string(), i, kind, None, None, Some(text))
        };
        let mut entries = vec![base_entry(
            "s".into(),
            0,
            TranscriptEntryKind::UserMessage,
            None,
            None,
            Some("SUMMARY".into()),
        )];
        entries.extend((0..12).map(turn));
        let parsed = ParsedTranscript {
            format_id: "test".into(),
            entries,
            files: Vec::new(),
            usage: Default::default(),
        };
        let doc = render_carryover(&parsed, &Summarized, 4 * 1024 * 1024, &|t| t.to_owned()).text;
        assert!(doc.len() > 600 * 1024, "{}", doc.len());

        let max = 128 * 1024;
        let parts = split_document(&doc, max);
        assert_eq!(parts.concat(), doc);
        assert!(parts.iter().all(|p| p.len() <= max));
        assert!(parts[0].contains("### summary\nSUMMARY"));
        // Turns that fit start a part; only the 300 KiB turn is cut mid-turn.
        let mid_turn = parts[1..].iter().filter(|p| !p.starts_with("### ")).count();
        assert_eq!(mid_turn, 2);
        let order: Vec<usize> = (0..12)
            .map(|i| doc.find(&format!("turn-{i:03}")).unwrap())
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn render_carryover_keeps_notice_summary_skips_injected_and_trims_oldest_post_summary_first() {
        struct FilteringParser;
        impl TranscriptParser for FilteringParser {
            fn format_id(&self) -> &'static str {
                "test"
            }
            fn discovery_layout(&self) -> TranscriptDiscoveryLayout {
                TranscriptDiscoveryLayout::RecursiveJsonl {
                    search_roots: &[],
                    skip_parent_dir: None,
                    subagents_subdir: None,
                    subagent_stem_prefix: None,
                }
            }
            fn parse(&self, _: &str) -> ParsedTranscript {
                unreachable!()
            }
            fn is_compaction_summary(&self, entry: &TranscriptEntry) -> bool {
                entry.kind == TranscriptEntryKind::Notice
                    && entry.raw_type.as_deref() == Some("checkpoint")
            }
            fn is_harness_injected(&self, entry: &TranscriptEntry) -> bool {
                entry.text.as_deref() == Some("HARNESS_BOILERPLATE")
            }
        }

        let mut summary = base_entry(
            "cp".into(),
            1,
            TranscriptEntryKind::Notice,
            None,
            Some("system"),
            Some("CHECKPOINT_SUMMARY_BODY".into()),
        );
        summary.raw_type = Some("checkpoint".into());

        let parsed = ParsedTranscript {
            format_id: "test".into(),
            entries: vec![
                base_entry(
                    "old".into(),
                    0,
                    TranscriptEntryKind::UserMessage,
                    None,
                    Some("user"),
                    Some("PRE_COMPACTION_TURN".into()),
                ),
                summary,
                base_entry(
                    "inj".into(),
                    2,
                    TranscriptEntryKind::UserMessage,
                    None,
                    Some("user"),
                    Some("HARNESS_BOILERPLATE".into()),
                ),
                base_entry(
                    "u1".into(),
                    3,
                    TranscriptEntryKind::UserMessage,
                    None,
                    Some("user"),
                    Some("oldest-post-summary-turn-aaaa".into()),
                ),
                base_entry(
                    "a1".into(),
                    3,
                    TranscriptEntryKind::AssistantMessage,
                    None,
                    Some("assistant"),
                    Some("middle-post-summary-turn-bbbb".into()),
                ),
                base_entry(
                    "u2".into(),
                    4,
                    TranscriptEntryKind::UserMessage,
                    None,
                    Some("user"),
                    Some("newest-turn-cccc".into()),
                ),
            ],
            files: Vec::new(),
            usage: Default::default(),
        };

        let full = render_carryover(&parsed, &FilteringParser, 4096, &|t| t.to_owned());
        assert_eq!(full.dropped, 0);
        assert!(!full.text.contains("PRE_COMPACTION_TURN"));
        assert!(!full.text.contains("HARNESS_BOILERPLATE"));
        assert!(full.text.contains("### summary\nCHECKPOINT_SUMMARY_BODY"));

        // Exact-fit budget keeps all turns with zero dropped.
        let exact = render_carryover(&parsed, &FilteringParser, full.text.len(), &|t| {
            t.to_owned()
        });
        assert_eq!(exact.dropped, 0);
        assert_eq!(exact.text, full.text);

        // Tighter budget preserves summary + newest turn and drops oldest post-summary turns first.
        let tight_budget = HEADER.len()
            + "### summary\nCHECKPOINT_SUMMARY_BODY".len()
            + 2
            + TRIMMED_MARKER.len()
            + 2
            + "### user\nnewest-turn-cccc".len();
        let trimmed = render_carryover(&parsed, &FilteringParser, tight_budget, &|t| t.to_owned());
        assert_eq!(trimmed.dropped, 2);
        assert!(trimmed.text.len() <= tight_budget);
        assert!(trimmed
            .text
            .contains("### summary\nCHECKPOINT_SUMMARY_BODY"));
        assert!(trimmed.text.contains(TRIMMED_MARKER));
        assert!(trimmed.text.contains("newest-turn-cccc"));
        assert!(!trimmed.text.contains("oldest-post-summary-turn-aaaa"));
        assert!(!trimmed.text.contains("middle-post-summary-turn-bbbb"));
    }

    fn fake_hash(bytes: &[u8]) -> String {
        // Simple deterministic 64-hex digest for unit testing in org-agent-runtime (no crypto dep).
        let mut h1: u64 = 0xcbf29ce484222325;
        let mut h2: u64 = 0x100000001b3;
        for &b in bytes {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(0x100000001b3);
            h2 = h2.wrapping_mul(31).wrapping_add(u64::from(b));
        }
        format!("{h1:016x}{h2:016x}{h1:016x}{h2:016x}")
    }

    #[test]
    fn context_projection_packet_v1_strict_serde_digest_and_delta_contract() {
        let parsed = ParsedTranscript {
            format_id: "codex".into(),
            entries: vec![
                base_entry(
                    "s".into(),
                    0,
                    TranscriptEntryKind::UserMessage,
                    None,
                    Some("user"),
                    Some("SUMMARY".into()),
                ),
                base_entry(
                    "u1".into(),
                    1,
                    TranscriptEntryKind::UserMessage,
                    None,
                    Some("user"),
                    Some("first user message".into()),
                ),
                base_entry(
                    "t1".into(),
                    2,
                    TranscriptEntryKind::ToolCall,
                    Some("Bash".into()),
                    Some("assistant"),
                    Some("secret tool call".into()),
                ),
                base_entry(
                    "th1".into(),
                    3,
                    TranscriptEntryKind::Thinking,
                    None,
                    Some("assistant"),
                    Some("private chain of thought".into()),
                ),
                base_entry(
                    "a1".into(),
                    4,
                    TranscriptEntryKind::AssistantMessage,
                    None,
                    Some("assistant"),
                    Some("verified assistant reply".into()),
                ),
            ],
            files: Vec::new(),
            usage: Default::default(),
        };
        let req = ProjectionBuildRequest {
            source_runtime: "codex",
            source_session_id: Some("sess-codex-1"),
            projection_mode: ProjectionMode::CrossHarnessSwitch,
            objective: "Continue TASK-433.2 implementation",
            delta: Some(ContextProjectionDelta {
                summary: "Added schema types".into(),
                provenance: "airlock:lease-1".into(),
            }),
            budget: 8192,
        };
        let projected =
            project_transcript(&parsed, &Summarized, &req, &|t| t.to_owned(), &fake_hash);
        let packet = projected.packet;
        assert_eq!(packet.version, CONTEXT_PROJECTION_PACKET_VERSION);
        assert_eq!(packet.source_runtime, "codex");
        assert_eq!(packet.source_session_id.as_deref(), Some("sess-codex-1"));
        assert_eq!(packet.projection_mode, ProjectionMode::CrossHarnessSwitch);
        assert_eq!(packet.compaction_summary.as_deref(), Some("SUMMARY"));
        assert_eq!(packet.turns.len(), 2);
        assert!(packet.validate(&fake_hash).is_ok());

        let doc = packet.render_document();
        assert!(doc.contains("### summary\nSUMMARY"));
        assert!(doc.contains("Continue TASK-433.2 implementation"));
        assert!(doc.contains("Added schema types"));
        assert!(doc.contains("first user message"));
        assert!(doc.contains("verified assistant reply"));
        assert!(!doc.contains("secret tool call"));
        assert!(!doc.contains("private chain of thought"));

        // Exact JSON round-trip succeeds.
        let json = serde_json::to_string(&packet).unwrap();
        let decoded: ContextProjectionPacket = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, packet);
        assert!(decoded.validate(&fake_hash).is_ok());

        // Unknown fields fail closed (`#[serde(deny_unknown_fields)]`).
        let mut val: serde_json::Value = serde_json::from_str(&json).unwrap();
        val.as_object_mut()
            .unwrap()
            .insert("legacy_document".into(), serde_json::json!("nope"));
        assert!(serde_json::from_value::<ContextProjectionPacket>(val).is_err());

        // Non-v1 version fails closed (Rule #7 exact-version match).
        for bad_ver in [0_u32, 2_u32] {
            let mut bad = packet.clone();
            bad.version = bad_ver;
            assert!(bad.validate(&fake_hash).is_err());
        }

        // Tampering any signed field fails digest verification.
        let mut tampered = packet.clone();
        tampered.objective = "tampered objective".into();
        assert!(tampered.validate(&fake_hash).is_err());

        let mut tampered_delta = packet.clone();
        tampered_delta.delta.as_mut().unwrap().provenance = "spoofed".into();
        assert!(tampered_delta.validate(&fake_hash).is_err());

        let mut tampered_mode = packet;
        tampered_mode.projection_mode = ProjectionMode::SubscriptionFailover;
        assert!(tampered_mode.validate(&fake_hash).is_err());
    }

    #[test]
    fn single_turn_transcript_export_keeps_canonical_framing_while_manual_document_is_verbatim() {
        let parsed = ParsedTranscript {
            format_id: "codex".into(),
            entries: vec![base_entry(
                "u1".into(),
                1,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("single user prompt".into()),
            )],
            files: Vec::new(),
            usage: Default::default(),
        };
        let req = ProjectionBuildRequest {
            source_runtime: "codex",
            source_session_id: Some("sess-1turn"),
            projection_mode: ProjectionMode::ManualImport,
            objective: "",
            delta: None,
            budget: 4096,
        };
        let projected =
            project_transcript(&parsed, &Summarized, &req, &|t| t.to_owned(), &fake_hash);
        assert!(
            projected.document.starts_with(HEADER),
            "1-turn transcript export must preserve canonical header: {}",
            projected.document
        );
        assert!(
            projected.document.contains("### user\nsingle user prompt"),
            "1-turn transcript export must preserve speaker heading: {}",
            projected.document
        );

        let manual = ContextProjectionPacket::from_manual_document(
            "custom imported text".into(),
            &fake_hash,
        );
        assert_eq!(manual.source_runtime, "manual");
        assert_eq!(manual.render_document(), "custom imported text");
    }
}
