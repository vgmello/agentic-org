//! Conversation carry-over (`TASK-391`): export an agent's conversation as one document, import
//! one for its next session, and open that session with it.
//!
//! Export reads like `member.session_transcript` and is authorized the same way. Import is for
//! the owner or a manager in the agent's reporting chain. The document is redacted at export and
//! again at import with the live vault secrets, sanitized, and fenced as untrusted data when it
//! is delivered. Its body is never logged.

use org_agent_runtime::carryover::fit_document;
use org_office::organization_family::records::BuiltinKey;
use org_proto::conversation::{
    ConversationExportResult, ConversationImportResult, MemberConversationExportParams,
    MemberConversationImportParams, MAX_CARRYOVER_BYTES, MAX_CARRYOVER_PART_BYTES,
};
use org_proto::sessions::SessionState;
use org_proto::{ApiError, ErrorCode};
use org_redact::sanitize::sanitize_untrusted_body;
use org_session_instructions::{compose_turn_objective, TurnSender, TurnTrigger};

use crate::credentials::rfc3339_now;
use crate::recovery::CarryoverRecord;

use super::SessionManager;

impl SessionManager {
    pub(super) fn export_conversation_inner(
        &self,
        caller_id: &str,
        hq_attested_owner: bool,
        params: &MemberConversationExportParams,
    ) -> Result<ConversationExportResult, ApiError> {
        let target = params.employee_id.as_str();
        if target != caller_id {
            self.authorize_owner_or_person_inner(caller_id, hq_attested_owner)?;
            self.authorize_chief_of_staff_target_inner(caller_id, hq_attested_owner, target)?;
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
        let home = self.office.agent_private_home_path(employee.id.as_str());
        let live_sid = self.live_runtime_session_id(employee.id.as_str());
        let secrets = self.redaction_secrets()?;
        let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
        crate::transcript::export_agent_conversation(
            &home,
            &self.config.runtimes,
            params.session_id.as_deref(),
            live_sid.as_deref(),
            budget,
            params.offset.unwrap_or(0),
            &refs,
        )
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::InvalidInput => invalid("offset is not a part boundary"),
            _ => ApiError::new(ErrorCode::StorageError, "could not read the conversation"),
        })?
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "no conversation to export"))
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
            .store
            .append_carryover_part(emp_id, params.offset, params.part.as_bytes())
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
            .take_carryover_part(emp_id)
            .map_err(|_| storage())?;
        let actual = ring::digest::digest(&ring::digest::SHA256, &bytes);
        if crate::transcript::hex(actual.as_ref()) != digest.to_ascii_lowercase() {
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
        let record = CarryoverRecord {
            version: 1,
            employee_id: emp_id.to_owned(),
            imported_by_name: sender.name,
            imported_by_handle: sender.handle,
            imported_by_relation: sender.relation,
            imported_at: rfc3339_now(),
            document,
        };
        self.store.write_carryover(&record).map_err(|_| storage())?;
        Ok(ConversationImportResult {
            employee_id: emp_id.to_owned(),
            bytes: record.document.len() as u64,
            committed: true,
        })
    }

    /// The pending carry-over of `emp_id`. A record that cannot be read fails the start rather
    /// than lose it.
    pub(super) fn pending_carryover(
        &self,
        emp_id: &str,
    ) -> Result<Option<CarryoverRecord>, ApiError> {
        self.store.read_carryover(emp_id).map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "could not read the imported conversation; import it again",
            )
        })
    }

    /// The opening input of a session that carries `record`, before `objective`. A runtime that
    /// cuts long openings gets the document trimmed to fit, oldest turns first (`TASK-391.1`).
    // shortcut: if the office restarts mid-turn, the replayed objective is fenced at 64 KiB and
    // the carry-over is cut; upgrade with slice 3's chunking.
    pub(super) fn carryover_objective(
        record: CarryoverRecord,
        objective: &str,
        max_opening_bytes: Option<usize>,
    ) -> String {
        let sender = TurnSender {
            name: record.imported_by_name,
            handle: record.imported_by_handle,
            relation: record.imported_by_relation,
        };
        let compose = |document: String| {
            compose_turn_objective(&TurnTrigger::CarryOver {
                imported_by: sender.clone(),
                document,
            })
        };
        let document_len = record.document.len();
        let mut opening = compose(record.document.clone());
        // The objective, its separator and a notice the launch may still prepend.
        let rest = objective.len() + 2 + 1024;
        if let Some(max) = max_opening_bytes.filter(|max| opening.len() + rest > *max) {
            let frame = opening.len().saturating_sub(document_len);
            let budget = max.saturating_sub(frame + rest);
            opening = compose(fit_document(&record.document, budget).into_owned());
        }
        if objective.is_empty() {
            opening
        } else {
            format!("{opening}\n\n{objective}")
        }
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

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}
