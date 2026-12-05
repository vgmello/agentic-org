//! Scoped Airlock context seeding and atomic delta-merge validation (`ADR-0048`, `TASK-433.3`).
//!
//! - [`build_airlock_seed_projection`] projects ONLY a required scoped objective and bounded,
//!   redacted, non-sensitive user/assistant turns into a signed [`ProjectionMode::AirlockSeed`]
//!   packet, provably excluding private task notes (`ADR-0031`), raw `messaging.db` history,
//!   compaction summaries, tool calls/outputs, thinking, and vault secrets.
//! - [`merge_projection_delta`] atomically validates schema version, canonical SHA-256 digest,
//!   caller-expected digest, provenance consistency, and byte bounds before redacting and
//!   fencing an Airlock return delta via [`TurnTrigger::AirlockDelta`].

use std::fmt;
use std::io;
use std::path::Path;

use org_agent_runtime::carryover::{
    project_airlock_seed_transcript, AirlockSeedProjectionRequest, ContextProjectionDelta,
    ContextProjectionPacket,
};
use org_agent_runtime::transcript::TranscriptParser;
use org_proto::conversation::{
    MAX_AIRLOCK_DELTA_BYTES, MAX_AIRLOCK_SEED_BYTES, MAX_AIRLOCK_SEED_TURNS, MAX_CARRYOVER_BYTES,
};
use org_redact::sanitize::{
    sanitize_untrusted_body, sanitize_untrusted_meta, MAX_META_FIELD_BYTES,
};
use org_session_instructions::{compose_turn_objective, TurnTrigger, MAX_TURN_BODY_BYTES};
use serde::{Deserialize, Serialize};

use super::discover::{discover_sessions, read_tail_utf8};
use super::export::sha256_hex;
use super::{find_parser, is_safe_session_id, select_session};

/// Most raw transcript bytes inspected while building a scoped Airlock seed (4 MiB).
const MAX_AIRLOCK_SOURCE_READ_BYTES: u64 = 4 * 1024 * 1024;

/// Failure returned fail-closed by Airlock seed construction or atomic delta-merge validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AirlockProjectionError {
    InvalidInput(String),
    DigestMismatch(String),
    ByteBoundExceeded(String),
    SensitiveContentRejected(String),
    SourceSessionNotFound(String),
    Storage(String),
}

impl fmt::Display for AirlockProjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg)
            | Self::DigestMismatch(msg)
            | Self::ByteBoundExceeded(msg)
            | Self::SensitiveContentRejected(msg)
            | Self::SourceSessionNotFound(msg)
            | Self::Storage(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for AirlockProjectionError {}

/// Inputs for building a scoped, bounded [`ProjectionMode::AirlockSeed`] packet (`TASK-433.3`).
#[derive(Debug, Clone)]
pub struct AirlockSeedRequest<'a> {
    /// Quarantined Airlock lease identifier (metadata only, sanitized into fence).
    pub lease_id: &'a str,
    /// Untrusted external surface identifier (e.g. `"web_search"`, `"github_pr"`).
    pub surface: &'a str,
    /// Optional explicit parent runtime session ID to project turns from.
    pub source_session_id: Option<&'a str>,
    /// Optional currently live parent runtime session ID (preferred when `source_session_id` is
    /// omitted).
    pub live_runtime_session_id: Option<&'a str>,
    /// Required scoped task objective for the Airlock worker.
    pub objective: &'a str,
    /// Maximum UTF-8 bytes allowed in the rendered seed document (`1..=MAX_AIRLOCK_SEED_BYTES`).
    pub max_bytes: usize,
    /// Maximum recent non-sensitive user/assistant turns kept (`<= MAX_AIRLOCK_SEED_TURNS`).
    pub max_turns: usize,
    /// Optional caller-supplied sensitive fragments (such as private task note excerpts) that
    /// MUST never appear in the objective or any kept turn.
    pub excluded_sensitive_fragments: &'a [&'a str],
}

/// Output of [`build_airlock_seed_projection`]: the signed v1 packet, its bounded plain document,
/// and the `org-session-instructions` [`TurnTrigger::AirlockSeed`] opening turn prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AirlockSeedResult {
    pub packet: ContextProjectionPacket,
    pub document: String,
    pub digest_sha256: String,
    pub fenced_seed_turn: String,
    pub kept_turns: u32,
    pub dropped_turns: u32,
}

/// Submitted Airlock return delta awaiting atomic digest, provenance, and byte-bound validation
/// before being queued or delivered back into the parent agent session (`TASK-433.3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AirlockDeltaMergeRequest {
    pub employee_id: String,
    pub lease_id: String,
    pub surface: String,
    pub provenance: String,
    pub retrieved_at: String,
    pub packet: ContextProjectionPacket,
    pub expected_digest_sha256: String,
    pub max_delta_bytes: usize,
}

/// Validated, redacted, and provenance-fenced Airlock delta ready for atomic queueing or
/// parent-session delivery (`ADR-0048` Layer 2, `TASK-433.3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedAirlockDelta {
    pub employee_id: String,
    pub lease_id: String,
    pub surface: String,
    pub provenance: String,
    pub retrieved_at: String,
    pub digest_sha256: String,
    pub delta: ContextProjectionDelta,
    pub delta_bytes: usize,
    pub fenced_turn_input: String,
}

/// Returns `true` when `text` contains markers of excluded private task notes (`ADR-0031`),
/// raw `messaging.db` history/dumps, or any caller-supplied sensitive fragment.
pub fn is_airlock_excluded_text(text: &str, excluded_fragments: &[&str]) -> bool {
    let lower = text.to_ascii_lowercase();
    let collapsed: String = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    let contains_any = |needle: &str| lower.contains(needle) || collapsed.contains(needle);
    for fragment in excluded_fragments {
        let trimmed = fragment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let frag_lower = trimmed.to_ascii_lowercase();
        let frag_collapsed: String = frag_lower.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.contains(trimmed)
            || lower.contains(&frag_lower)
            || (!frag_collapsed.is_empty() && collapsed.contains(&frag_collapsed))
        {
            return true;
        }
    }
    const PRIVATE_NOTE_MARKERS: &[&str] = &[
        "task-notes.db",
        "private/task-notes",
        "private_notes",
        "private-notes",
        "private_note_id",
        "<<<private_note",
        "\"kind\":\"private_note\"",
        "\"kind\": \"private_note\"",
        "agent-os note ",
        "[private note]",
    ];
    if PRIVATE_NOTE_MARKERS.iter().any(|m| contains_any(m)) {
        return true;
    }
    const MESSAGING_DB_MARKERS: &[&str] = &[
        "messaging.db",
        "<<<untrusted_message",
        "=== office mid-turn notice",
        "agent-os msg inbox",
        "agent-os msg history",
        "agent-os msg read",
    ];
    if MESSAGING_DB_MARKERS.iter().any(|m| contains_any(m)) {
        return true;
    }
    if contains_any("select ") && contains_any(" from messages") {
        return true;
    }
    if contains_any("\"conversation_id\"")
        && (contains_any("\"local_seq\"") || contains_any("\"origin_seq\""))
    {
        return true;
    }
    false
}

/// Builds a bounded, redacted [`ProjectionMode::AirlockSeed`] packet containing ONLY the scoped
/// objective and non-sensitive conversation turns (`ADR-0048`, `TASK-433.3` AC #1).
///
/// Structurally never reads `task-notes.db`, `messaging.db`, or credential files; excludes
/// compaction summaries, tool calls/results, thinking, harness boilerplate, private-note or
/// messaging-dump turns, and scrubs live `active_secrets` through `org-redact`.
pub fn build_airlock_seed_projection(
    private_home: &Path,
    runtimes: &[&dyn TranscriptParser],
    req: &AirlockSeedRequest<'_>,
    active_secrets: &[&str],
) -> Result<AirlockSeedResult, AirlockProjectionError> {
    validate_meta_field("lease_id", req.lease_id)?;
    validate_meta_field("surface", req.surface)?;
    if req.objective.trim().is_empty() {
        return Err(AirlockProjectionError::InvalidInput(
            "airlock seed objective must not be empty".to_owned(),
        ));
    }
    if req.max_bytes == 0 || req.max_bytes > MAX_AIRLOCK_SEED_BYTES {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "airlock seed max_bytes must be between 1 and {MAX_AIRLOCK_SEED_BYTES}"
        )));
    }
    if req.max_turns > MAX_AIRLOCK_SEED_TURNS {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "airlock seed max_turns must be at most {MAX_AIRLOCK_SEED_TURNS}"
        )));
    }
    if let Some(sid) = req.source_session_id {
        if !is_safe_session_id(sid) {
            return Err(AirlockProjectionError::InvalidInput(
                "invalid source_session_id for airlock seed".to_owned(),
            ));
        }
    }
    if is_airlock_excluded_text(req.objective, req.excluded_sensitive_fragments) {
        return Err(AirlockProjectionError::SensitiveContentRejected(
            "airlock seed objective references excluded private note or raw messaging data"
                .to_owned(),
        ));
    }

    let redact = |text: &str| {
        sanitize_untrusted_body(
            &crate::redact::redact_text(text, active_secrets),
            req.max_bytes,
        )
    };
    let clean_objective = redact(req.objective.trim());
    if is_airlock_excluded_text(&clean_objective, req.excluded_sensitive_fragments) {
        return Err(AirlockProjectionError::SensitiveContentRejected(
            "airlock seed objective references excluded private note or raw messaging data"
                .to_owned(),
        ));
    }
    let is_turn_allowed =
        |text: &str| !is_airlock_excluded_text(text, req.excluded_sensitive_fragments);

    let (packet, document, kept_turns, dropped_turns) =
        project_seed_from_home(private_home, runtimes, req, &is_turn_allowed, &redact)?;

    if packet.objective.trim().is_empty() {
        return Err(AirlockProjectionError::InvalidInput(
            "airlock seed objective is empty after redaction or byte budget".to_owned(),
        ));
    }
    if document.len() > req.max_bytes {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "airlock seed document ({} bytes) exceeded max_bytes ({})",
            document.len(),
            req.max_bytes
        )));
    }
    packet
        .validate(&sha256_hex)
        .map_err(|msg| AirlockProjectionError::DigestMismatch(msg.to_owned()))?;
    let digest_sha256 = packet.digest_sha256.clone();
    let fenced_seed_turn = compose_turn_objective(&TurnTrigger::AirlockSeed {
        lease_id: req.lease_id.to_owned(),
        surface: req.surface.to_owned(),
        objective: packet.objective.clone(),
        document: document.clone(),
    });
    Ok(AirlockSeedResult {
        packet,
        document,
        digest_sha256,
        fenced_seed_turn,
        kept_turns,
        dropped_turns,
    })
}

fn project_seed_from_home(
    private_home: &Path,
    runtimes: &[&dyn TranscriptParser],
    req: &AirlockSeedRequest<'_>,
    is_turn_allowed: &dyn Fn(&str) -> bool,
    redact: &dyn Fn(&str) -> String,
) -> Result<(ContextProjectionPacket, String, u32, u32), AirlockProjectionError> {
    let target_and_canon = private_home.canonicalize().ok().and_then(|canon_home| {
        let mut discovered = discover_sessions(&canon_home, runtimes);
        discovered.sort_by_key(|a| std::cmp::Reverse(a.modified_ms));
        select_session(
            &discovered,
            req.source_session_id,
            req.live_runtime_session_id,
        )
        .cloned()
        .map(|target| (canon_home, target))
    });

    let Some((canon_home, target)) = target_and_canon else {
        if let Some(requested) = req.source_session_id {
            return Err(AirlockProjectionError::SourceSessionNotFound(format!(
                "source session `{requested}` not found for airlock seed"
            )));
        }
        let packet = ContextProjectionPacket::for_airlock_seed_objective_only(
            "airlock",
            req.objective,
            req.max_bytes,
            redact,
            &sha256_hex,
        );
        let document = packet.render_document();
        return Ok((packet, document, 0, 0));
    };

    let Some(parser) = find_parser(runtimes, target.format_id) else {
        return Err(AirlockProjectionError::SourceSessionNotFound(format!(
            "transcript parser `{}` is unavailable",
            target.format_id
        )));
    };
    let raw = read_tail_utf8(&target.path, &canon_home, MAX_AIRLOCK_SOURCE_READ_BYTES)
        .map_err(|e| AirlockProjectionError::Storage(format!("reading transcript failed: {e}")))?;
    let parsed = parser.parse(&raw);
    let build_req = AirlockSeedProjectionRequest {
        source_runtime: target.format_id,
        source_session_id: Some(target.session_id.as_str()),
        objective: req.objective,
        budget: req.max_bytes,
        max_turns: req.max_turns,
    };
    let projected = project_airlock_seed_transcript(
        &parsed,
        parser,
        &build_req,
        is_turn_allowed,
        redact,
        &sha256_hex,
    );
    Ok((
        projected.packet,
        projected.document,
        projected.turns,
        projected.dropped,
    ))
}

/// Atomically validates schema version, canonical SHA-256 digest, expected digest, provenance
/// consistency, and strict byte bounds for an Airlock return delta before redacting and
/// wrapping it in [`TurnTrigger::AirlockDelta`] (`ADR-0048`, `TASK-433.3` AC #3).
///
/// Pure and side-effect free: any validation or byte-bound violation fails closed before a
/// caller queues or delivers anything to the parent agent session.
pub fn merge_projection_delta(
    req: &AirlockDeltaMergeRequest,
    active_secrets: &[&str],
) -> Result<ValidatedAirlockDelta, AirlockProjectionError> {
    if !is_safe_employee_id(&req.employee_id) {
        return Err(AirlockProjectionError::InvalidInput(
            "invalid employee_id for projection delta merge".to_owned(),
        ));
    }
    validate_meta_field("lease_id", &req.lease_id)?;
    validate_meta_field("surface", &req.surface)?;
    validate_meta_field("provenance", &req.provenance)?;
    validate_meta_field("retrieved_at", &req.retrieved_at)?;

    if req.max_delta_bytes == 0 || req.max_delta_bytes > MAX_AIRLOCK_DELTA_BYTES {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "max_delta_bytes must be between 1 and {MAX_AIRLOCK_DELTA_BYTES}"
        )));
    }
    if !is_lower_sha256_hex(&req.expected_digest_sha256) {
        return Err(AirlockProjectionError::DigestMismatch(
            "expected_digest_sha256 must be 64 lowercase hex characters".to_owned(),
        ));
    }
    let canonical_bytes = req.packet.canonical_payload_bytes();
    if canonical_bytes.len() > MAX_CARRYOVER_BYTES {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "projection packet payload ({} bytes) exceeds MAX_CARRYOVER_BYTES ({MAX_CARRYOVER_BYTES})",
            canonical_bytes.len()
        )));
    }
    req.packet
        .validate(&sha256_hex)
        .map_err(|msg| AirlockProjectionError::DigestMismatch(msg.to_owned()))?;
    if req.packet.digest_sha256 != req.expected_digest_sha256 {
        return Err(AirlockProjectionError::DigestMismatch(
            "projection packet digest_sha256 does not match expected_digest_sha256".to_owned(),
        ));
    }
    let Some(raw_delta) = req.packet.delta.as_ref() else {
        return Err(AirlockProjectionError::InvalidInput(
            "projection packet carries no delta to merge".to_owned(),
        ));
    };
    if raw_delta.provenance.trim().is_empty() || raw_delta.summary.trim().is_empty() {
        return Err(AirlockProjectionError::InvalidInput(
            "projection delta provenance and summary must not be empty".to_owned(),
        ));
    }
    if raw_delta.provenance.trim() != req.provenance.trim() {
        return Err(AirlockProjectionError::InvalidInput(
            "projection delta provenance does not match request provenance".to_owned(),
        ));
    }
    if raw_delta.summary.len() > req.max_delta_bytes {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "projection delta summary ({} bytes) exceeds max_delta_bytes ({})",
            raw_delta.summary.len(),
            req.max_delta_bytes
        )));
    }

    let redacted_summary = crate::redact::redact_text(raw_delta.summary.trim(), active_secrets);
    let sanitized_summary = sanitize_untrusted_body(&redacted_summary, MAX_CARRYOVER_BYTES);
    if sanitized_summary.trim().is_empty() {
        return Err(AirlockProjectionError::InvalidInput(
            "projection delta summary is empty after sanitization".to_owned(),
        ));
    }
    if sanitized_summary.len() > req.max_delta_bytes {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "sanitized delta summary ({} bytes) exceeds max_delta_bytes ({})",
            sanitized_summary.len(),
            req.max_delta_bytes
        )));
    }
    let clean_provenance = sanitize_untrusted_meta(&req.provenance, MAX_META_FIELD_BYTES);
    let fenced_turn_input = compose_turn_objective(&TurnTrigger::AirlockDelta {
        provenance: req.provenance.clone(),
        surface: req.surface.clone(),
        lease_id: req.lease_id.clone(),
        retrieved_at: req.retrieved_at.clone(),
        digest_sha256: req.packet.digest_sha256.clone(),
        summary: sanitized_summary.clone(),
    });
    if fenced_turn_input.len() > MAX_TURN_BODY_BYTES {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "fenced AirlockDelta turn ({} bytes) exceeds MAX_TURN_BODY_BYTES ({MAX_TURN_BODY_BYTES})",
            fenced_turn_input.len()
        )));
    }
    let delta_bytes = sanitized_summary.len();
    Ok(ValidatedAirlockDelta {
        employee_id: req.employee_id.clone(),
        lease_id: req.lease_id.clone(),
        surface: req.surface.clone(),
        provenance: clean_provenance.clone(),
        retrieved_at: req.retrieved_at.clone(),
        digest_sha256: req.packet.digest_sha256.clone(),
        delta: ContextProjectionDelta {
            provenance: clean_provenance,
            summary: sanitized_summary,
        },
        delta_bytes,
        fenced_turn_input,
    })
}

/// Validates and maps an I/O storage failure into [`AirlockProjectionError::Storage`].
pub(crate) fn map_storage_error(err: io::Error) -> AirlockProjectionError {
    AirlockProjectionError::Storage(err.to_string())
}

fn validate_meta_field(name: &str, value: &str) -> Result<(), AirlockProjectionError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AirlockProjectionError::InvalidInput(format!(
            "airlock {name} must not be empty"
        )));
    }
    if trimmed.len() > MAX_META_FIELD_BYTES {
        return Err(AirlockProjectionError::ByteBoundExceeded(format!(
            "airlock {name} exceeds {MAX_META_FIELD_BYTES} bytes"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(AirlockProjectionError::InvalidInput(format!(
            "airlock {name} must not contain control characters"
        )));
    }
    Ok(())
}

fn is_safe_employee_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_lower_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
#[path = "airlock_tests.rs"]
mod tests;
