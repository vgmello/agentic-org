//! Conversation carry-over (`TASK-391`): export an agent's conversation as one document, import
//! one for its next session, and open that session with it.
//!
//! Export reads like `member.session_transcript` and is authorized the same way. Import is for
//! the owner or a manager in the agent's reporting chain. The document is redacted at export and
//! again at import with the live vault secrets, sanitized, and fenced as untrusted data when it
//! is delivered. Its body is never logged.

use org_agent_runtime::carryover::split_document;
use org_office::organization_family::records::BuiltinKey;
use org_proto::conversation::{
    ConversationExportResult, ConversationImportResult, MemberConversationExportParams,
    MemberConversationImportParams, MAX_CARRYOVER_BYTES, MAX_CARRYOVER_PART_BYTES,
};
use org_proto::sessions::SessionState;
use org_proto::{ApiError, ErrorCode};
use org_redact::sanitize::sanitize_untrusted_body;
use org_session_instructions::{compose_turn_objective, TurnSender, TurnTrigger};

use std::collections::VecDeque;
use std::sync::Arc;

use crate::credentials::rfc3339_now;
use crate::pump::{CarryoverDelivery, CarryoverPart};
use crate::recovery::{CarryoverProgress, CarryoverRecord};

use super::SessionManager;

/// Exports held between their parts, oldest first: at most four documents of up to 4 MiB.
pub(super) type ExportSnapshots = VecDeque<(String, Arc<crate::transcript::RenderedConversation>)>;
const MAX_EXPORT_SNAPSHOTS: usize = 4;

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
            self.export_snapshots()
                .iter()
                .find(|(emp, doc)| emp == emp_id && doc.digest == digest)
                .map(|(_, doc)| Arc::clone(doc))
                .ok_or_else(|| {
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
        let mut snapshots = self.export_snapshots();
        snapshots.retain(|(emp, doc)| !(emp == emp_id && doc.digest == rendered.digest));
        if offset != 0 || part.next_offset.is_some() {
            if snapshots.len() == MAX_EXPORT_SNAPSHOTS {
                snapshots.pop_front();
            }
            snapshots.push_back((emp_id.to_owned(), rendered));
        }
        Ok(part)
    }

    fn export_snapshots(&self) -> std::sync::MutexGuard<'_, ExportSnapshots> {
        self.export_snapshots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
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
            .inspect_err(|_| self.store.discard_carryover_part(emp_id))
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

    /// The pending carry-over of `emp_id`, its digest and delivered progress. A record that
    /// cannot be read fails the start rather than lose it.
    pub(super) fn pending_carryover(
        &self,
        emp_id: &str,
    ) -> Result<Option<(CarryoverRecord, String, CarryoverProgress)>, ApiError> {
        self.store.pending_carryover(emp_id).map_err(|_| {
            ApiError::new(
                ErrorCode::StorageError,
                "could not read the imported conversation; import it again",
            )
        })
    }

    /// The opening turns of a session that carries `record`, resuming after `done`: the rest of
    /// the document in parts that each fit the runtime's opening limit, in order (`TASK-391.1`).
    ///
    /// Parts are sized from the carry-over frame overhead only (never subtracting `objective.len()`).
    /// When the launch turn (`objective`, `attachment_ids`, `task_ref`) fits on the last part
    /// within `max_opening_bytes`, it is folded onto that part and the returned `bool` is `true`;
    /// otherwise the caller keeps `objective` and `attachment_ids` to queue as the next turn.
    /// Returns `None` when nothing is left to send.
    pub(crate) fn carryover_delivery(
        record: CarryoverRecord,
        digest: String,
        done: CarryoverProgress,
        objective: &str,
        attachment_ids: &[String],
        task_ref: Option<&str>,
        max_opening_bytes: Option<usize>,
    ) -> Option<(CarryoverDelivery, bool)> {
        if record.document.is_empty() || done.bytes == record.document.len() as u64 {
            return None;
        }
        let sender = TurnSender {
            name: record.imported_by_name,
            handle: record.imported_by_handle,
            relation: record.imported_by_relation,
        };
        let compose = |document: &str, part: u32, parts: u32| {
            compose_turn_objective(&TurnTrigger::CarryOver {
                imported_by: sender.clone(),
                document: document.to_owned(),
                part,
                parts,
            })
        };
        // A progress that does not fit this document resends it whole rather than skip any.
        let start = usize::try_from(done.bytes)
            .ok()
            .filter(|&at| at < record.document.len() && record.document.is_char_boundary(at))
            .unwrap_or(0);
        let done = if start == 0 {
            CarryoverProgress::default()
        } else {
            done
        };
        // Size parts from the carry-over frame overhead only (with room for long part numbers and
        // framing), never subtracting `objective.len()`.
        let frame_overhead = compose("", u32::MAX, u32::MAX)
            .len()
            .max(compose("", u32::MAX - 1, u32::MAX).len())
            + 1024;
        let max = max_opening_bytes.map_or(usize::MAX, |max| max.saturating_sub(frame_overhead));
        let pieces = split_document(&record.document[start..], max);
        if pieces.is_empty() {
            return None;
        }
        let total_parts = done.parts + pieces.len() as u32;
        let mut bytes = done.bytes;
        let has_launch_turn = !objective.is_empty() || !attachment_ids.is_empty();
        let mut folded_launch_turn = false;
        let parts = pieces
            .into_iter()
            .zip(done.parts + 1..)
            .map(|(piece, part)| {
                bytes += piece.len() as u64;
                let last = part == total_parts;
                let base_text = compose(piece, part, total_parts);
                let fits_launch = last
                    && has_launch_turn
                    && max_opening_bytes.is_none_or(|limit| {
                        let sep_and_obj = if objective.is_empty() {
                            0
                        } else {
                            2 + objective.len()
                        };
                        base_text.len().saturating_add(sep_and_obj) <= limit
                    });
                if fits_launch {
                    folded_launch_turn = true;
                    let text = if objective.is_empty() {
                        base_text
                    } else {
                        format!("{base_text}\n\n{objective}")
                    };
                    CarryoverPart {
                        text,
                        objective: objective.to_owned(),
                        attachment_ids: attachment_ids.to_vec(),
                        task_id: task_ref.map(str::to_owned),
                        progress: CarryoverProgress { parts: part, bytes },
                        last,
                    }
                } else {
                    CarryoverPart {
                        text: base_text,
                        objective: String::new(),
                        attachment_ids: Vec::new(),
                        task_id: (last && !has_launch_turn)
                            .then(|| task_ref.map(str::to_owned))
                            .flatten(),
                        progress: CarryoverProgress { parts: part, bytes },
                        last,
                    }
                }
            })
            .collect::<std::collections::VecDeque<_>>();
        Some((CarryoverDelivery { digest, parts }, folded_launch_turn))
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
