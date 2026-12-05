//! Conversation carry-over (`TASK-391`): export an agent's conversation as one document, import
//! one for its next session, and open that session with it.
//!
//! Export reads like `member.session_transcript` and is authorized the same way. Import is for
//! the owner or a manager in the agent's reporting chain. The document is redacted at export and
//! again at import with the live vault secrets, sanitized, and fenced as untrusted data when it
//! is delivered. Its body is never logged.

use org_agent_runtime::carryover::{
    ContextProjectionDelta, ContextProjectionPacket, ProjectionMode,
};
use org_context_projection::{
    AirlockDeltaMergeRequest, AirlockProjectionError, AirlockSeedRequest, AirlockSeedResult,
};
use org_office::organization_family::records::{BuiltinKey, Employee};
use org_proto::conversation::{
    ConversationExportResult, ConversationImportResult, MemberConversationExportParams,
    MemberConversationImportParams, MAX_CARRYOVER_BYTES, MAX_CARRYOVER_PART_BYTES,
};
use org_proto::sessions::{SessionState, SessionView};
use org_proto::{ApiError, ErrorCode};
use org_redact::sanitize::sanitize_untrusted_body;

use std::sync::Arc;

use crate::credentials::rfc3339_now;
use crate::partition::PartitionKey;
use crate::recovery::{CarryoverProgress, ContextProjectionRecord};

use super::SessionManager;

/// How a validated Airlock return delta is handed back to its parent agent session (`TASK-433.3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AirlockDeltaDeliveryMode {
    /// Deliver the `TurnTrigger::AirlockDelta` fenced turn directly to the parent session (reusing
    /// its live warm session when available or starting a fresh supervised turn).
    DeliverToSession {
        task_ref: Option<String>,
        partition: Option<PartitionKey>,
    },
    /// Atomically merge and stage the validated delta into the parent agent's `CarryoverStore`
    /// (`carryover.v1.json`) for its next cold start.
    StageForNextStart,
}

/// Result of atomically validating and queueing/delivering an Airlock projection delta
/// (`TASK-433.3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedAirlockDeltaDelivery {
    pub employee_id: String,
    pub lease_id: String,
    pub digest_sha256: String,
    pub delta_bytes: usize,
    pub fenced_turn_input: String,
    pub session: Option<SessionView>,
}

impl SessionManager {
    pub(super) fn export_conversation_inner(
        &self,
        caller_id: &str,
        hq_attested_owner: bool,
        params: &MemberConversationExportParams,
    ) -> Result<ConversationExportResult, ApiError> {
        let target = params.employee_id.as_str();
        if target != caller_id {
            self.authorize_owner_only_inner(caller_id, hq_attested_owner)?;
        }
        if let Some(ref sid) = params.session_id {
            if !crate::transcript::is_safe_session_id(sid) {
                return Err(invalid("invalid session_id"));
            }
        }
        let budget = params.max_bytes.map_or(MAX_CARRYOVER_BYTES, |n| n as usize);
        if budget == 0 || budget > MAX_CARRYOVER_BYTES {
            return Err(invalid(format!(
                "max_bytes must be between 1 and {MAX_CARRYOVER_BYTES}"
            )));
        }
        let employee = self.require_agent(target)?;
        let emp_id = employee.id.as_str();
        let offset = params.offset.unwrap_or(0);
        let rendered = if offset == 0 {
            let home = self.office.agent_private_home_path(emp_id);
            let live_sid = self.live_runtime_session_id(emp_id);
            let secrets = self.redaction_secrets()?;
            let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
            let rendered = crate::transcript::render_agent_conversation(
                &home,
                &self.config.runtimes.transcript_parsers(),
                params.session_id.as_deref(),
                live_sid.as_deref(),
                budget,
                &refs,
            )
            .map_err(|_| ApiError::new(ErrorCode::StorageError, "could not read the conversation"))?
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "no conversation to export"))?;
            Arc::new(rendered)
        } else {
            let digest = params
                .digest
                .as_deref()
                .ok_or_else(|| invalid("a part after the first names the document's digest"))?;
            self.export_snapshots.get(emp_id, digest).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::Conflict,
                    "this export is no longer held; export again from the first part",
                )
            })?
        };
        let part = rendered
            .part(offset)
            .map_err(|_| invalid("offset is not a part boundary"))?;
        // Retain even after the final part: other readers and final-page retries share this digest.
        if offset != 0 || part.next_offset.is_some() {
            self.export_snapshots.retain(emp_id, rendered);
        } else {
            self.export_snapshots.remove(emp_id, &rendered.digest);
        }
        Ok(part)
    }

    pub(super) fn import_conversation_inner(
        &self,
        caller_id: &str,
        hq_attested_owner: bool,
        params: &MemberConversationImportParams,
    ) -> Result<ConversationImportResult, ApiError> {
        if params.part.len() > MAX_CARRYOVER_PART_BYTES {
            return Err(invalid(format!(
                "a part holds at most {MAX_CARRYOVER_PART_BYTES} bytes"
            )));
        }
        let employee = self.require_agent(&params.employee_id)?;
        if employee.builtin_key == Some(BuiltinKey::ChiefOfStaff) {
            return Err(ApiError::new(
                ErrorCode::NotAuthorized,
                "a conversation cannot be imported for the Chief of Staff",
            ));
        }
        let manager =
            crate::provenance::sender_in_reports_to_chain(&self.office, &employee, caller_id);
        if !manager {
            self.authorize_owner_only_inner(caller_id, hq_attested_owner)
                .map_err(|_| {
                    ApiError::new(
                        ErrorCode::NotAuthorized,
                        "only the owner or a manager of this agent may import its conversation",
                    )
                })?;
        }
        let emp_id = employee.id.as_str();
        if self.turn_in_progress(emp_id) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "the agent is running a turn; import after it finishes",
            ));
        }
        let staged = self
            .store.carryover()
            .append_carryover_part(emp_id, params.offset, params.part.as_bytes())
            .inspect_err(|_| self.store.carryover().discard_carryover_part(emp_id))
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::InvalidInput => ApiError::new(
                    ErrorCode::Conflict,
                    format!(
                        "part out of order, or the document is over {MAX_CARRYOVER_BYTES} bytes; start again at offset 0"
                    ),
                ),
                _ => ApiError::new(ErrorCode::StorageError, "could not stage the conversation"),
            })?;
        let Some(digest) = params.digest.as_deref() else {
            return Ok(ConversationImportResult {
                employee_id: emp_id.to_owned(),
                bytes: staged,
                committed: false,
            });
        };
        let storage = || ApiError::new(ErrorCode::StorageError, "could not store the conversation");
        let bytes = self
            .store
            .carryover()
            .take_carryover_part(emp_id)
            .map_err(|_| storage())?;
        if crate::sha256_hex(&bytes) != digest.to_ascii_lowercase() {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "the document does not match its digest; import it again",
            ));
        }
        let document = String::from_utf8(bytes).map_err(|_| invalid("document is not UTF-8"))?;
        if document.trim().is_empty() {
            return Err(invalid("document is empty"));
        }
        let secrets = self.redaction_secrets()?;
        let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
        let document = sanitize_untrusted_body(
            &crate::redact::redact_text(&document, &refs),
            MAX_CARRYOVER_BYTES,
        );
        let sender = self.turn_sender_attested(&employee, caller_id, hq_attested_owner);
        let packet = ContextProjectionPacket::from_manual_document(
            document,
            &org_context_projection::sha256_hex,
        );
        let bytes = packet.render_document().len() as u64;
        let record = ContextProjectionRecord {
            employee_id: emp_id.to_owned(),
            imported_by_name: sender.name,
            imported_by_handle: sender.handle,
            imported_by_relation: sender.relation,
            imported_at: rfc3339_now(),
            packet,
        };
        self.store
            .carryover()
            .write_carryover(&record)
            .map_err(|_| storage())?;
        Ok(ConversationImportResult {
            employee_id: emp_id.to_owned(),
            bytes,
            committed: true,
        })
    }

    /// Deterministically projects `employee`'s prior transcript into a signed
    /// [`ContextProjectionPacket`] v1 and stages it in the projection store for automatic delivery
    /// across harness switches, subscription failovers, or refused native resumes (`TASK-433.2`).
    ///
    /// Never overwrites an explicit manual import, never invokes an LLM, and returns `Ok(None)`
    /// cleanly when no prior transcript exists yet.
    pub(super) fn stage_auto_projection(
        &self,
        employee: &Employee,
        source_session_id: Option<&str>,
        mode: ProjectionMode,
        delta: Option<ContextProjectionDelta>,
    ) -> Result<Option<(ContextProjectionRecord, String, CarryoverProgress)>, ApiError> {
        let emp_id = employee.id.as_str();
        if self.store.carryover().has_pending_manual_import(emp_id) {
            return self.pending_carryover(emp_id);
        }
        let home = self.office.agent_private_home_path(emp_id);
        let secrets = self.redaction_secrets()?;
        let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
        let Ok(Some(rendered)) = org_context_projection::export_context_projection(
            &home,
            &self.config.runtimes.transcript_parsers(),
            source_session_id,
            source_session_id,
            mode,
            "",
            delta,
            MAX_CARRYOVER_BYTES,
            &refs,
        ) else {
            return Ok(None);
        };
        let record = ContextProjectionRecord {
            employee_id: emp_id.to_owned(),
            imported_by_name: "Office Supervisor".to_owned(),
            imported_by_handle: None,
            imported_by_relation: "office_supervisor".to_owned(),
            imported_at: rfc3339_now(),
            packet: rendered.packet,
        };
        // Chief of Staff serves isolated per-caller partitions (`TASK-80.1`); never persist a
        // caller's projected conversation to the unpartitioned `carryover.v1.json` store where an
        // aborted launch or partition reset could expose it to another caller or partition.
        if employee.builtin_key == Some(BuiltinKey::ChiefOfStaff) {
            let ephemeral_id = format!("ephemeral-auto:{}", rendered.digest);
            return Ok(Some((record, ephemeral_id, CarryoverProgress::default())));
        }
        if self.store.carryover().write_carryover(&record).is_err() {
            return Ok(None);
        }
        self.pending_carryover(emp_id)
    }

    /// The pending projection of `emp_id`, its generation identity and delivered progress. A
    /// record that cannot be read fails the start rather than lose it.
    pub(super) fn pending_carryover(
        &self,
        emp_id: &str,
    ) -> Result<Option<(ContextProjectionRecord, String, CarryoverProgress)>, ApiError> {
        self.store
            .carryover()
            .pending_carryover(emp_id)
            .map_err(|_| {
                ApiError::new(
                    ErrorCode::StorageError,
                    "could not read the imported conversation; import it again",
                )
            })
    }

    /// Builds a scoped, bounded [`ProjectionMode::AirlockSeed`] packet for an active agent,
    /// redacting live vault/binding secrets and excluding private task notes (`ADR-0031`), raw
    /// `messaging.db` history, compaction summaries, tools, and thinking (`TASK-433.3` AC #1).
    pub fn build_airlock_seed_for_employee(
        &self,
        employee_id: &str,
        req: &AirlockSeedRequest<'_>,
    ) -> Result<AirlockSeedResult, ApiError> {
        let employee = self.require_agent(employee_id)?;
        let emp_id = employee.id.as_str();
        // Chief of Staff serves isolated per-caller partitions in one shared private home; never
        // fall back to `live_runtime_session_id` or the newest transcript on disk across callers.
        let is_cos = employee.builtin_key == Some(BuiltinKey::ChiefOfStaff);
        if is_cos && req.source_session_id.is_none() {
            return Err(ApiError::new(
                ErrorCode::NotAuthorized,
                "building an Airlock seed for the Chief of Staff requires an explicit caller-scoped source_session_id",
            ));
        }
        let home = self.office.agent_private_home_path(emp_id);
        let live_sid = if is_cos {
            None
        } else {
            self.live_runtime_session_id(emp_id)
        };
        let secrets = self.redaction_secrets()?;
        let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let effective_req = AirlockSeedRequest {
            live_runtime_session_id: if is_cos {
                None
            } else {
                req.live_runtime_session_id.or(live_sid.as_deref())
            },
            ..req.clone()
        };
        org_context_projection::build_airlock_seed_projection(
            &home,
            &self.config.runtimes.transcript_parsers(),
            &effective_req,
            &refs,
        )
        .map_err(map_airlock_projection_error)
    }

    /// Atomically validates digest, schema version, provenance, and byte bounds for an Airlock
    /// return delta BEFORE queueing or delivering the [`org_session_instructions::TurnTrigger::AirlockDelta`]
    /// fenced turn back into the parent agent session (`ADR-0048`, `TASK-433.3` AC #3).
    pub fn merge_projection_delta(
        &self,
        req: &AirlockDeltaMergeRequest,
        mode: AirlockDeltaDeliveryMode,
    ) -> Result<MergedAirlockDeltaDelivery, ApiError> {
        let employee = self.require_active_agent(&req.employee_id)?;
        let emp_id = employee.id.as_str();
        if employee.builtin_key == Some(BuiltinKey::ChiefOfStaff) {
            match &mode {
                AirlockDeltaDeliveryMode::StageForNextStart => {
                    return Err(ApiError::new(
                        ErrorCode::NotAuthorized,
                        "an Airlock delta cannot be staged in the unpartitioned carryover store for the Chief of Staff",
                    ));
                }
                AirlockDeltaDeliveryMode::DeliverToSession {
                    partition: None, ..
                } => {
                    return Err(ApiError::new(
                        ErrorCode::NotAuthorized,
                        "delivering an Airlock delta to the Chief of Staff requires an explicit caller partition",
                    ));
                }
                AirlockDeltaDeliveryMode::DeliverToSession {
                    partition: Some(_), ..
                } => {}
            }
        }
        let secrets = self.redaction_secrets()?;
        let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
        // Atomic validation first: zero session, wake, or store side effects on any failure.
        let validated = org_context_projection::merge_projection_delta(req, &refs)
            .map_err(map_airlock_projection_error)?;

        let session = match mode {
            AirlockDeltaDeliveryMode::StageForNextStart => {
                self.store
                    .carryover()
                    .merge_projection_delta(req, &refs, &rfc3339_now())
                    .map_err(map_airlock_projection_error)?;
                None
            }
            AirlockDeltaDeliveryMode::DeliverToSession {
                task_ref,
                partition,
            } => {
                let audit_entry = serde_json::json!({
                    "type": "airlock_delta_merged",
                    "lease_id": validated.lease_id,
                    "surface": validated.surface,
                    "provenance": validated.provenance,
                    "digest_sha256": validated.digest_sha256,
                    "delta_bytes": validated.delta_bytes,
                    "at": rfc3339_now(),
                });
                let view = self.spawn_or_send_autonomous_with_attachments(
                    &employee,
                    validated.fenced_turn_input.clone(),
                    Vec::new(),
                    None,
                    task_ref.as_deref(),
                    audit_entry,
                    partition,
                )?;
                Some(view)
            }
        };

        Ok(MergedAirlockDeltaDelivery {
            employee_id: emp_id.to_owned(),
            lease_id: validated.lease_id,
            digest_sha256: validated.digest_sha256,
            delta_bytes: validated.delta_bytes,
            fenced_turn_input: validated.fenced_turn_input,
            session,
        })
    }

    fn turn_in_progress(&self, emp_id: &str) -> bool {
        let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        reg.starting.contains(emp_id)
            || reg.live.get(emp_id).is_some_and(|handle| {
                let state = handle.state.lock().unwrap_or_else(|p| p.into_inner());
                matches!(
                    state.state,
                    SessionState::Starting | SessionState::Running | SessionState::WaitingApproval
                )
            })
    }
}

fn map_airlock_projection_error(err: AirlockProjectionError) -> ApiError {
    match err {
        AirlockProjectionError::SourceSessionNotFound(msg) => {
            ApiError::new(ErrorCode::NotFound, msg)
        }
        AirlockProjectionError::Storage(msg) => ApiError::new(ErrorCode::StorageError, msg),
        AirlockProjectionError::InvalidInput(msg)
        | AirlockProjectionError::DigestMismatch(msg)
        | AirlockProjectionError::ByteBoundExceeded(msg)
        | AirlockProjectionError::SensitiveContentRejected(msg) => {
            ApiError::new(ErrorCode::InvalidRequest, msg)
        }
    }
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}
