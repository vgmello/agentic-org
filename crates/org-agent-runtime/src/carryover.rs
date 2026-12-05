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
const AIRLOCK_SEED_HEADER: &str = "# Scoped Airlock context\n\n\
This bounded context contains only the scoped objective and redacted non-sensitive turns for a \
quarantined Airlock worker (tools, thinking, compaction summaries, private notes, raw messaging \
history, and secrets excluded).\n\n";

fn header_for(mode: ProjectionMode) -> &'static str {
    match mode {
        ProjectionMode::AirlockSeed => AIRLOCK_SEED_HEADER,
        _ => HEADER,
    }
}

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

/// Inputs for projecting a scoped, bounded [`ProjectionMode::AirlockSeed`] packet (`ADR-0048`,
/// `TASK-433.3`).
pub struct AirlockSeedProjectionRequest<'a> {
    /// Source runtime identifier (for example `"claude"`, `"codex"`, `"agy"`, or `"airlock"`).
    pub source_runtime: &'a str,
    /// Source runtime session ID, if projected from a persisted transcript.
    pub source_session_id: Option<&'a str>,
    /// Required scoped task objective carried to the quarantined Airlock worker.
    pub objective: &'a str,
    /// Maximum rendered document byte budget.
    pub budget: usize,
    /// Maximum number of recent non-sensitive user/assistant turns retained.
    pub max_turns: usize,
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

    /// Builds a signed objective-only [`ProjectionMode::AirlockSeed`] packet when the parent
    /// agent has no prior transcript or zero eligible non-sensitive turns (`TASK-433.3`).
    pub fn for_airlock_seed_objective_only(
        source_runtime: &str,
        objective: &str,
        budget: usize,
        redact: &dyn Fn(&str) -> String,
        sha256_hex: &dyn Fn(&[u8]) -> String,
    ) -> Self {
        let max_obj = budget.saturating_sub(AIRLOCK_SEED_HEADER.len() + "### objective\n".len());
        let objective = cut_bytes(&redact(objective.trim()), max_obj);
        let mut packet = Self {
            version: CONTEXT_PROJECTION_PACKET_VERSION,
            source_runtime: source_runtime.to_owned(),
            source_session_id: None,
            projection_mode: ProjectionMode::AirlockSeed,
            objective,
            compaction_summary: None,
            turns: Vec::new(),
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
        format!("{}{}", header_for(self.projection_mode), parts.join("\n\n"))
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
    let header_len = header_for(req.projection_mode).len();
    let (summary, turns, dropped) =
        fit_structured(raw_summary, raw_turns, effective_budget, header_len, false);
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

/// Projects `parsed` deterministically into a scoped, bounded [`ProjectionMode::AirlockSeed`]
/// packet containing ONLY the redacted scoped objective and non-sensitive user/assistant turns
/// (`ADR-0048`, `TASK-433.3`).
///
/// Compaction summaries, tool calls/results, thinking, harness boilerplate, and any entry rejected
/// by `is_turn_allowed` are excluded; remaining turns are capped by `req.max_turns` and
/// `req.budget` (trimming oldest turns first).
pub fn project_airlock_seed_transcript(
    parsed: &ParsedTranscript,
    parser: &dyn TranscriptParser,
    req: &AirlockSeedProjectionRequest<'_>,
    is_turn_allowed: &dyn Fn(&str) -> bool,
    redact: &dyn Fn(&str) -> String,
    sha256_hex: &dyn Fn(&[u8]) -> String,
) -> ProjectedConversation {
    let (mut allowed_turns, mut dropped) =
        collect_airlock_seed_turns(parsed, parser, is_turn_allowed, redact);
    if allowed_turns.len() > req.max_turns {
        let excess = allowed_turns.len() - req.max_turns;
        allowed_turns = allowed_turns.split_off(excess);
        dropped = dropped.saturating_add(excess as u32);
    }
    let header_len = AIRLOCK_SEED_HEADER.len();
    let initial_marker = if dropped > 0 {
        TRIMMED_MARKER.len() + 2
    } else {
        0
    };
    let max_obj = req
        .budget
        .saturating_sub(header_len + "### objective\n".len() + initial_marker);
    let mut objective = cut_bytes(&redact(req.objective.trim()), max_obj);
    let fixed_extra = extra_overhead(&objective, None);
    let effective_budget = req.budget.saturating_sub(fixed_extra);
    let (_, mut turns, budget_dropped) = fit_structured(
        None,
        allowed_turns,
        effective_budget,
        header_len,
        dropped > 0,
    );
    dropped = dropped.saturating_add(budget_dropped);
    if dropped > 0 && turns.is_empty() {
        let max_obj_with_marker = req
            .budget
            .saturating_sub(header_len + "### objective\n".len() + TRIMMED_MARKER.len() + 2);
        objective = cut_bytes(&objective, max_obj_with_marker);
    }
    let mut packet = ContextProjectionPacket {
        version: CONTEXT_PROJECTION_PACKET_VERSION,
        source_runtime: req.source_runtime.to_owned(),
        source_session_id: req.source_session_id.map(str::to_owned),
        projection_mode: ProjectionMode::AirlockSeed,
        objective,
        compaction_summary: None,
        turns,
        dropped_turns: dropped,
        delta: None,
        digest_sha256: String::new(),
    };
    while !packet.turns.is_empty() && packet.render_document().len() > req.budget {
        packet.turns.remove(0);
        packet.dropped_turns = packet.dropped_turns.saturating_add(1);
    }
    if packet.dropped_turns > 0
        && packet.turns.is_empty()
        && packet.render_document().len() > req.budget
    {
        let max_obj_with_marker = req
            .budget
            .saturating_sub(header_len + "### objective\n".len() + TRIMMED_MARKER.len() + 2);
        packet.objective = cut_bytes(&packet.objective, max_obj_with_marker);
    }
    let kept_turns = packet.turns.len() as u32;
    let dropped_turns = packet.dropped_turns;
    let document = packet.render_document();
    packet.seal(sha256_hex);
    ProjectedConversation {
        packet,
        document,
        turns: kept_turns,
        dropped: dropped_turns,
    }
}

fn collect_airlock_seed_turns(
    parsed: &ParsedTranscript,
    parser: &dyn TranscriptParser,
    is_turn_allowed: &dyn Fn(&str) -> bool,
    redact: &dyn Fn(&str) -> String,
) -> (Vec<ProjectionTurn>, u32) {
    let start = parsed
        .entries
        .iter()
        .rposition(|e| parser.is_compaction_summary(e))
        .map_or(0, |idx| idx + 1);
    let mut turns: Vec<ProjectionTurn> = Vec::new();
    let mut dropped: u32 = 0;
    for entry in parsed.entries.iter().skip(start) {
        if parser.is_harness_injected(entry) {
            continue;
        }
        let role = match entry.kind {
            TranscriptEntryKind::UserMessage => ProjectionTurnRole::User,
            TranscriptEntryKind::AssistantMessage => ProjectionTurnRole::Assistant,
            _ => continue,
        };
        let Some(line) = parser.conversation_text(entry) else {
            continue;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !is_turn_allowed(line) {
            dropped = dropped.saturating_add(1);
            continue;
        }
        let redacted = redact(line);
        let redacted = redacted.trim();
        if redacted.is_empty() || !is_turn_allowed(redacted) {
            dropped = dropped.saturating_add(1);
            continue;
        }
        match turns.last_mut() {
            Some(last) if last.role == role => {
                let mut merged = String::with_capacity(last.text.len() + 1 + redacted.len());
                merged.push_str(&last.text);
                merged.push('\n');
                merged.push_str(redacted);
                if !is_turn_allowed(&merged) {
                    // Reject the merged pair if adjacent same-role entries combine into an
                    // excluded marker (for example SQL split across two user messages).
                    turns.pop();
                    dropped = dropped.saturating_add(2);
                } else {
                    last.text = merged;
                }
            }
            _ => turns.push(ProjectionTurn {
                role,
                text: redacted.to_owned(),
            }),
        }
    }
    (turns, dropped)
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
    header_len: usize,
    already_dropped: bool,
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
            return header_len;
        }
        let marker = if has_marker { TRIMMED_MARKER.len() } else { 0 };
        header_len + summary_block_len + marker + bytes + (parts - 1) * 2
    };
    let mut dropped = 0usize;
    if doc_len(already_dropped, kept_bytes, rest.len()) > budget {
        while dropped < rest.len() && doc_len(true, kept_bytes, rest.len() - dropped) > budget {
            kept_bytes -= block_len(&rest[dropped]);
            dropped += 1;
        }
    }
    let kept = rest.split_off(dropped);
    if kept.is_empty() {
        if let Some(ref mut s) = summary {
            let max_summary = budget.saturating_sub(header_len + "### summary\n".len());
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
    let (summary, kept, dropped) = fit_structured(summary, turns, budget, HEADER.len(), false);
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
#[path = "carryover_tests.rs"]
mod tests;
