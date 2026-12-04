//! Conversation carry-over (`TASK-391`): export an agent's conversation as one plain document,
//! and import it as the opening message of the agent's next session, on any runtime.

use serde::{Deserialize, Serialize};

use crate::calls::Call;
use crate::sessions::TranscriptFormat;

/// Largest carry-over document: 4 MiB of UTF-8, about 1M tokens. An export is untrimmed by default.
pub const MAX_CARRYOVER_BYTES: usize = 4 * 1024 * 1024;
/// Most document bytes in one export or import part: even escaped six-fold in JSON, a part stays
/// under the 1 MiB wire frame ([`crate::MAX_FRAME_BYTES`]).
pub const MAX_CARRYOVER_PART_BYTES: usize = 128 * 1024;
/// Exact version of [`ContextProjectionPacket`]; any other version is rejected fail-closed.
pub const CONTEXT_PROJECTION_PACKET_VERSION: u32 = 1;

/// Why a [`ContextProjectionPacket`] was projected (`ADR-0048`, `TASK-433.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionMode {
    ManualImport,
    CrossHarnessSwitch,
    SubscriptionFailover,
    ResumeFallback,
    AirlockSeed,
}

/// Speaker role of one projected turn inside [`ContextProjectionPacket`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionTurnRole {
    User,
    Assistant,
}

/// One redacted, sanitized conversational turn inside [`ContextProjectionPacket`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionTurn {
    pub role: ProjectionTurnRole,
    pub text: String,
}

/// Optional structured delta carried inside [`ContextProjectionPacket`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextProjectionDelta {
    pub provenance: String,
    pub summary: String,
}

/// Canonical v1 harness-agnostic context projection packet (`ADR-0048`, `TASK-433.2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextProjectionPacket {
    pub version: u32,
    pub source_runtime: String,
    pub source_session_id: Option<String>,
    pub projection_mode: ProjectionMode,
    pub objective: String,
    pub compaction_summary: Option<String>,
    pub turns: Vec<ProjectionTurn>,
    pub dropped_turns: u32,
    pub delta: Option<ContextProjectionDelta>,
    pub digest_sha256: String,
}

/// `member.conversation_export`: renders an agent's latest (or named) conversation and returns
/// the part starting at `offset`. The first part renders the document once; later parts name
/// its digest and are cut from that snapshot, so a busy agent's export stays consistent.
pub struct MemberConversationExport;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberConversationExportParams {
    pub employee_id: String,
    /// Runtime session to export; the live or most recent one when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Document budget in bytes, at most [`MAX_CARRYOVER_BYTES`] (the default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
    /// Byte offset of the part to return (0 when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// The digest the first part returned: every later part is cut from that same document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationExportResult {
    /// The part of the document at the requested offset.
    pub part: String,
    /// The whole document's size in bytes.
    pub bytes: u64,
    /// Offset of the next part; absent on the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
    /// SHA-256 of the whole document, lowercase hex.
    pub digest: String,
    pub turns: u32,
    pub dropped_turns: u32,
    /// The runtime format the conversation was read from.
    pub format: TranscriptFormat,
}

impl Call for MemberConversationExport {
    const METHOD: &'static str = "member.conversation_export";
    type Params = MemberConversationExportParams;
    type Result = ConversationExportResult;
}

/// `member.conversation_import`: stages one part of a document the agent's next session opens
/// with. Parts arrive in order (`offset` equals the bytes staged so far; 0 starts over); the part
/// carrying `digest` commits the whole document, which must hash to it.
pub struct MemberConversationImport;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberConversationImportParams {
    pub command_id: String,
    pub employee_id: String,
    pub offset: u64,
    pub part: String,
    /// SHA-256 of the whole document, lowercase hex: present only on the last part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationImportResult {
    pub employee_id: String,
    /// Bytes staged so far, or the stored document's size once committed.
    pub bytes: u64,
    pub committed: bool,
}

impl Call for MemberConversationImport {
    const METHOD: &'static str = "member.conversation_import";
    type Params = MemberConversationImportParams;
    type Result = ConversationImportResult;
}
