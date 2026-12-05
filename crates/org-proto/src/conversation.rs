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
/// Maximum UTF-8 bytes carried by a scoped `ProjectionMode::AirlockSeed` packet (`ADR-0048`,
/// `TASK-433.3`).
pub const MAX_AIRLOCK_SEED_BYTES: usize = 64 * 1024;
/// Maximum number of non-sensitive conversation turns kept in one `ProjectionMode::AirlockSeed`
/// packet (`TASK-433.3`).
pub const MAX_AIRLOCK_SEED_TURNS: usize = 16;
/// Maximum UTF-8 bytes accepted for one Airlock insight/result delta summary (`ADR-0048`,
/// `TASK-433.3`).
pub const MAX_AIRLOCK_DELTA_BYTES: usize = 32 * 1024;
/// Exact version of [`ContextProjectionPacket`]; any other version is rejected fail-closed.
pub const CONTEXT_PROJECTION_PACKET_VERSION: u32 = 1;

/// Why a [`ContextProjectionPacket`] was projected (`ADR-0048`, `TASK-433.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionMode {
    /// Explicit operator or manager conversation import (`member.conversation_import`).
    ManualImport,
    /// Automatic projection across different runtime harnesses (`Claude <-> Codex <-> Agy`).
    CrossHarnessSwitch,
    /// Automatic projection across subscriptions or `SameConnectionOnly` connections.
    SubscriptionFailover,
    /// Automatic projection after a runtime refuses native resume (`StartFailure::ResumeFailed`).
    ResumeFallback,
    /// Scoped, bounded projection seeding an ephemeral Airlock worker (`ADR-0048`).
    AirlockSeed,
}

/// Speaker role of one projected turn inside [`ContextProjectionPacket`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionTurnRole {
    /// User / caller turn text.
    User,
    /// Assistant reply text.
    Assistant,
}

/// One redacted, sanitized conversational turn inside [`ContextProjectionPacket`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionTurn {
    /// Speaker role (`user` or `assistant`).
    pub role: ProjectionTurnRole,
    /// Redacted, sanitized plain text of the turn.
    pub text: String,
}

/// Optional structured delta carried inside [`ContextProjectionPacket`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextProjectionDelta {
    /// Origin identifier of the delta (for example, an Airlock lease provenance tag).
    pub provenance: String,
    /// Redacted, sanitized delta summary text.
    pub summary: String,
}

/// Canonical v1 harness-agnostic context projection packet (`ADR-0048`, `TASK-433.2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextProjectionPacket {
    /// Exact packet schema version (must equal [`CONTEXT_PROJECTION_PACKET_VERSION`]).
    pub version: u32,
    /// Runtime format ID that produced the transcript (e.g. `"claude"`, `"codex"`, `"agy"`, `"manual"`).
    pub source_runtime: String,
    /// Optional runtime session ID from the source harness.
    pub source_session_id: Option<String>,
    /// Reason this projection packet was generated.
    pub projection_mode: ProjectionMode,
    /// Optional scoped objective text carried ahead of the turns.
    pub objective: String,
    /// Optional latest compaction checkpoint summary from the source transcript.
    pub compaction_summary: Option<String>,
    /// Chronological redacted user/assistant turns retained within budget.
    pub turns: Vec<ProjectionTurn>,
    /// Number of oldest post-summary turns dropped to fit the target byte budget.
    pub dropped_turns: u32,
    /// Optional structured insight/result delta merged into the projection.
    pub delta: Option<ContextProjectionDelta>,
    /// Lowercase hex SHA-256 digest over the canonical packet payload.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_projection_packet_wire_round_trip_and_deny_unknown_fields() {
        let packet = ContextProjectionPacket {
            version: CONTEXT_PROJECTION_PACKET_VERSION,
            source_runtime: "codex".into(),
            source_session_id: Some("sess-wire-1".into()),
            projection_mode: ProjectionMode::CrossHarnessSwitch,
            objective: "Continue task".into(),
            compaction_summary: Some("Checkpoint".into()),
            turns: vec![
                ProjectionTurn {
                    role: ProjectionTurnRole::User,
                    text: "hello".into(),
                },
                ProjectionTurn {
                    role: ProjectionTurnRole::Assistant,
                    text: "world".into(),
                },
            ],
            dropped_turns: 1,
            delta: Some(ContextProjectionDelta {
                provenance: "airlock:lease-1".into(),
                summary: "validated insight".into(),
            }),
            digest_sha256: "a".repeat(64),
        };
        let encoded = serde_json::to_string(&packet).unwrap();
        let decoded: ContextProjectionPacket = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, packet);

        let mut extra: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        extra
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), serde_json::json!(true));
        assert!(serde_json::from_value::<ContextProjectionPacket>(extra).is_err());
    }
}
