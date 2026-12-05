//! Manager/lead notification on fresh `recovery_required` transitions and read-only
//! recovery-required session snapshots for the owner Inbox (`T-A417` Slice 2).

use std::collections::BTreeMap;
use std::sync::Arc;

use org_office::organization_family::records::{Employee, EmployeeKind, EmployeeStatus};
use org_office::MailboxCommitInput;
use org_proto::msg::{
    is_urgent, json_string_len, Message, MessageHeader, MessageLifecycleState, MessagePriority,
    Meta, KIND_INFO, OFFICE_SENDER,
};
use org_proto::org::Position;
use org_proto::sessions::SessionState;
use org_proto::ApiError;

use crate::credentials::{now_ms, rfc3339_now};
use crate::pump::PumpCommand;
use crate::redact::redact_text;
use crate::redact::sanitize::sanitize_single_line_display;
use crate::wake::{PendingWakeItem, PendingWakeQueueRecord, WakeKind};

use super::{set_waiting_messages_count, spawn_bg_worker, SessionManager};

/// Callback invoked outside state locks whenever any agent enters or exits `recovery_required`.
/// Carries the committed office-originated notification header when a fresh manager DM was sent.
pub type RecoveryChangeHook = Arc<dyn Fn(Option<MessageHeader>) + Send + Sync>;

/// Safe, redacted metadata snapshot of one agent currently blocked in `recovery_required`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryRequiredSession {
    pub employee_id: String,
    pub office_id: String,
    pub reason: Option<String>,
    pub updated_at: Option<String>,
    pub pending_wake_count: u32,
}

impl SessionManager {
    /// Registers an office-local observer notified whenever any agent enters or clears
    /// `recovery_required` (`T-A417` Slice 2).
    pub fn set_recovery_change_hook(&self, hook: RecoveryChangeHook) {
        *self
            .recovery_change_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(hook);
    }

    pub(crate) fn notify_recovery_changed(&self, notice_header: Option<MessageHeader>) {
        let hook = self
            .recovery_change_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(cb) = hook {
            cb(notice_header);
        }
    }

    /// Persists durable `recovery_required = true` and notifies the agent's manager/lead only on
    /// a fresh `false -> true` transition. Must be called without holding session/registry locks.
    pub(crate) fn persist_and_notify_recovery_required(
        &self,
        employee_id: &str,
        run_id: Option<&str>,
        session_id: Option<&str>,
        runtime_session_id: Option<&str>,
        reason: Option<&str>,
        dispatch_wake: bool,
    ) {
        if let Ok(true) = self.store.persist_recovery_required_with_reason(
            employee_id,
            run_id,
            session_id,
            runtime_session_id,
            reason,
        ) {
            self.on_recovery_required_entered(employee_id, reason, dispatch_wake);
        }
    }

    /// Called strictly outside session/employee/store locks when `employee_id` freshly transitions
    /// into `recovery_required` (`false -> true`). Fails safely: messaging and wake errors are
    /// logged and never abort recovery persistence.
    ///
    /// Pass `dispatch_wake = false` during startup recovery or office shutdown so an agent manager
    /// gets its durable `pending-wakes.v1.json` item without spawning prematurely before the
    /// office socket is live (or while tearing down).
    pub(crate) fn on_recovery_required_entered(
        &self,
        employee_id: &str,
        reason: Option<&str>,
        dispatch_wake: bool,
    ) {
        let header = self.send_recovery_required_dm(employee_id, reason, dispatch_wake);
        self.notify_recovery_changed(header);
    }

    /// Returns a lock-free-of-I/O, redacted snapshot of all agents currently in `recovery_required`
    /// (combining persisted `active-turn.v1.json` records and live in-memory handles). Strictly
    /// enforces owner-only caller authorization, matching [`SessionManager::clear_stall_lock`].
    pub fn recovery_required_sessions_for(
        &self,
        caller_id: &str,
    ) -> Result<Vec<RecoveryRequiredSession>, ApiError> {
        self.authorize_owner_only(caller_id)?;
        let active_tokens = self.bindings.active_tokens();
        let durable = self.office.durable_root().display().to_string();
        let runtime = self.office.runtime_root().display().to_string();
        let secrets = build_secret_refs(&active_tokens, &durable, &runtime);
        let office_id = self.office.info().office_id.clone();

        let mut by_emp: BTreeMap<String, RecoveryRequiredSession> = BTreeMap::new();
        if let Ok(records) = self.store.list_recovery_required_turns() {
            for rec in records {
                let pending_wake_count = self.pending_wake_count_for(&rec.employee_id);
                let reason = rec
                    .recovery_reason
                    .as_deref()
                    .and_then(|r| clean_redacted_line(r, &secrets));
                let updated_at = (!rec.updated_at.is_empty()).then_some(rec.updated_at);
                by_emp.insert(
                    rec.employee_id.clone(),
                    RecoveryRequiredSession {
                        employee_id: rec.employee_id,
                        office_id: office_id.clone(),
                        reason,
                        updated_at,
                        pending_wake_count,
                    },
                );
            }
        }

        // Also include any live in-memory handle already marked `RecoveryRequired` whose persisted
        // record might not yet exist or lacks `last_error`.
        let handles: Vec<(
            String,
            Arc<std::sync::Mutex<crate::pump::SessionRuntimeState>>,
        )> = {
            let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
            reg.live
                .iter()
                .map(|(emp_id, handle)| (emp_id.clone(), Arc::clone(&handle.state)))
                .collect()
        };
        for (employee_id, state) in handles {
            let live_entry = {
                let guard = state.lock().unwrap_or_else(|p| p.into_inner());
                if guard.recovery_required || guard.state == SessionState::RecoveryRequired {
                    Some((guard.office_id.clone(), guard.last_error.clone()))
                } else {
                    None
                }
            };
            let Some((live_office_id, live_error)) = live_entry else {
                continue;
            };
            let live_reason = live_error
                .as_deref()
                .and_then(|r| clean_redacted_line(r, &secrets));
            by_emp
                .entry(employee_id.clone())
                .and_modify(|existing| {
                    if existing.reason.is_none() {
                        existing.reason = live_reason.clone();
                    }
                })
                .or_insert_with(|| RecoveryRequiredSession {
                    pending_wake_count: self.pending_wake_count_for(&employee_id),
                    employee_id,
                    office_id: live_office_id,
                    reason: live_reason,
                    updated_at: None,
                });
        }

        Ok(by_emp.into_values().collect())
    }

    fn pending_wake_count_for(&self, employee_id: &str) -> u32 {
        self.store
            .read_pending_wakes(employee_id)
            .ok()
            .flatten()
            .map_or(0, |q| q.items.len().min(u32::MAX as usize) as u32)
    }

    fn send_recovery_required_dm(
        &self,
        employee_id: &str,
        reason: Option<&str>,
        dispatch_wake: bool,
    ) -> Option<MessageHeader> {
        let emp = match self.office.load_employee(employee_id) {
            Ok(Some(emp)) => emp,
            Ok(None) => return None,
            Err(err) => {
                log_notify_err(employee_id, &err);
                return None;
            }
        };
        if emp.kind != EmployeeKind::Agent || emp.status == EmployeeStatus::Inactive {
            return None;
        }
        let snapshot = self.office.org_snapshot().ok();
        let recipient = self.resolve_recovery_recipient(&emp, snapshot.as_ref())?;
        let org_position = snapshot
            .as_ref()
            .map_or(Position { epoch: 1, seq: 0 }, |s| s.position);

        let active_tokens = self.bindings.active_tokens();
        let durable = self.office.durable_root().display().to_string();
        let runtime = self.office.runtime_root().display().to_string();
        let secrets = build_secret_refs(&active_tokens, &durable, &runtime);

        let safe_handle = clean_redacted_line(&emp.handle, &secrets);
        let safe_name = clean_redacted_line(&emp.name, &secrets);
        let member_ref = safe_handle
            .as_deref()
            .map(|h| format!("@{h}"))
            .unwrap_or_else(|| employee_id.to_owned());

        let persisted_reason = if reason.is_none() {
            self.store
                .read_active_turn(employee_id)
                .ok()
                .flatten()
                .and_then(|rec| rec.recovery_reason)
        } else {
            None
        };
        let safe_reason = reason
            .or(persisted_reason.as_deref())
            .and_then(|r| clean_redacted_line(r, &secrets));
        let pending_wakes = self.pending_wake_count_for(employee_id);
        let recovery_cmd = format!("agentic-org agent clear-stall --member {member_ref}");

        let subject = format!("Agent {member_ref} requires recovery");
        let mut lines = Vec::with_capacity(4);
        match safe_name.as_deref() {
            Some(name) if Some(name) != safe_handle.as_deref() => lines.push(format!(
                "Agent {name} ({member_ref}) entered recovery_required and cannot run turns until cleared."
            )),
            _ => lines.push(format!(
                "Agent {member_ref} entered recovery_required and cannot run turns until cleared."
            )),
        }
        if let Some(reason_line) = safe_reason.as_deref() {
            lines.push(format!("Reason: {reason_line}"));
        }
        if pending_wakes > 0 {
            lines.push(format!("Pending wakes: {pending_wakes}"));
        }
        lines.push(format!("To recover: `{recovery_cmd}`"));
        let body = lines.join("\n");

        let mut meta = Meta::new();
        meta.insert("event".into(), serde_json::json!("recovery_required"));
        meta.insert("agent_id".into(), serde_json::json!(employee_id));
        if let Some(handle) = safe_handle.as_deref() {
            meta.insert("agent_handle".into(), serde_json::json!(handle));
        }
        if pending_wakes > 0 {
            meta.insert("pending_wakes".into(), serde_json::json!(pending_wakes));
        }
        meta.insert("recovery_command".into(), serde_json::json!(recovery_cmd));
        let meta_bytes = serde_json::to_vec(&meta).map_or(0, |b| b.len() as u64);

        let recipient_id = recipient.id.as_str().to_owned();
        let recipient_is_agent = recipient.kind == EmployeeKind::Agent;
        let id = self.office.mint_id().as_str().to_owned();
        let priority = MessagePriority::High;
        let content_hash =
            crate::sha256_hex(format!("{recipient_id}:{KIND_INFO}:{subject}:{body}").as_bytes());
        let header = MessageHeader {
            id: id.clone(),
            thread_id: id,
            reply_to: None,
            from_member_id: OFFICE_SENDER.into(),
            from_display_name: OFFICE_SENDER.into(),
            to_member_id: recipient_id.clone(),
            to_display_name: recipient.name,
            kind: KIND_INFO.into(),
            priority,
            urgent: is_urgent(KIND_INFO, priority),
            subject: Some(subject),
            created_at: rfc3339_now(),
            expires_at: None,
            ttl_ms: None,
            body_bytes: json_string_len(&body) as u64,
            meta_bytes,
            local_seq: 0,
            state: MessageLifecycleState::Unread,
            triage_gen: 0,
            snoozed_until: None,
            snooze_after_task: false,
            snooze_note: None,
            read_at: None,
            expired_waiting_person: false,
            sender_kind: None,
            audience: None,
        };
        let input = MailboxCommitInput {
            message: Message {
                header,
                body,
                meta,
                attachments: Vec::new(),
            },
            origin_office_id: self.office.info().office_id.clone(),
            origin_incarnation: self.office.journal_incarnation().to_owned(),
            origin_seq: None,
            org_position,
            content_hash,
            initial_state: MessageLifecycleState::Unread,
        };
        match self.office.mailbox_commit(input) {
            Ok(Ok(committed)) if committed.inserted => {
                let committed_msg = committed.stored.message;
                if recipient_is_agent {
                    self.enqueue_recovery_notice_wake(
                        &recipient_id,
                        &committed_msg.header.id,
                        committed_msg.body,
                        &secrets,
                        dispatch_wake,
                    );
                }
                Some(committed_msg.header)
            }
            Ok(Ok(_)) => None,
            Ok(Err(api_err)) => {
                log_notify_err(employee_id, &api_err.message);
                None
            }
            Err(err) => {
                log_notify_err(employee_id, &err);
                None
            }
        }
    }

    /// Durably queues a `WakeKind::DirectMessage` wake for an agent manager/lead so idle agents
    /// wake up (immediately on live transitions, or via `spawn_wake_retry_loop` after startup)
    /// and busy warm managers receive `waiting_messages` + mid-turn delivery.
    fn enqueue_recovery_notice_wake(
        &self,
        recipient_id: &str,
        message_id: &str,
        summary: String,
        secrets: &[&str],
        dispatch_wake: bool,
    ) {
        let item = PendingWakeItem {
            item_id: format!("msg:{message_id}:{recipient_id}"),
            kind: WakeKind::DirectMessage,
            sender_id: OFFICE_SENDER.into(),
            sender_name: OFFICE_SENDER.into(),
            sender_handle: None,
            sender_relation: Some("office_supervisor".into()),
            sender_is_person: false,
            audience: None,
            conversation_id: None,
            source_id: message_id.to_owned(),
            summary,
            enqueued_at_ms: now_ms(),
            attachment_ids: Vec::new(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        };
        {
            let _lock = self.employee_locks.lock(recipient_id);
            let mut queue = match self.store.read_pending_wakes(recipient_id) {
                Ok(Some(q)) => q,
                Ok(None) => PendingWakeQueueRecord::empty(recipient_id),
                Err(err) => {
                    log_notify_err(recipient_id, &err);
                    return;
                }
            };
            queue.push_dedup(item);
            if let Err(err) = self.store.write_pending_wakes_redacted(&queue, secrets) {
                log_notify_err(recipient_id, &err);
                return;
            }
            set_waiting_messages_count(&self.waiting_messages, recipient_id, queue.items.len());
        }
        if !dispatch_wake {
            return;
        }
        {
            let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(handle) = reg.live.get(recipient_id).filter(|h| h.supports_mid_turn) {
                let _ = handle.tx.send(PumpCommand::NotifyPendingWakes);
            }
        }
        if let Some(mgr) = self.weak_self().and_then(|w| w.upgrade()) {
            let target = recipient_id.to_owned();
            spawn_bg_worker(&mgr, "org-recovery-wake", move |m| {
                let _ = m.process_due_wakes_for(&target);
            });
        }
    }

    /// Resolves the notification target for `stuck`: immediate manager (`reports_to_employee_id`),
    /// falling back to home team lead, falling back to active owner; skips self and inactive
    /// (deactivated/offboarded) recipients.
    pub(crate) fn resolve_recovery_recipient(
        &self,
        stuck: &Employee,
        snapshot: Option<&org_proto::OrgSnapshot>,
    ) -> Option<Employee> {
        let stuck_id = stuck.id.as_str();
        let mut candidates: Vec<String> = Vec::with_capacity(3);
        if let Some(mgr_id) = stuck.reports_to_employee_id.as_ref() {
            candidates.push(mgr_id.as_str().to_owned());
        }
        if let Some(snap) = snapshot {
            if let Some(lead_id) = snap
                .teams
                .iter()
                .find(|t| t.id == stuck.home_team_id.as_str())
                .and_then(|t| t.lead_member_id.as_ref())
            {
                candidates.push(lead_id.clone());
            }
        }
        let owner_id = self.office.effective_owner_member_id();
        if owner_id != self.office.info().office_id {
            candidates.push(owner_id);
        }
        for candidate_id in candidates {
            if candidate_id == stuck_id {
                continue;
            }
            if let Ok(Some(emp)) = self.office.load_employee(&candidate_id) {
                if emp.status != EmployeeStatus::Inactive {
                    return Some(emp);
                }
            }
        }
        None
    }
}

fn build_secret_refs<'a>(
    active_tokens: &'a [String],
    durable_root: &'a str,
    runtime_root: &'a str,
) -> Vec<&'a str> {
    let mut secrets: Vec<&'a str> = active_tokens.iter().map(String::as_str).collect();
    if durable_root.len() >= 6 {
        secrets.push(durable_root);
    }
    if runtime_root.len() >= 6 {
        secrets.push(runtime_root);
    }
    secrets
}

fn clean_redacted_line(raw: &str, secrets: &[&str]) -> Option<String> {
    let safe = sanitize_single_line_display(&redact_text(raw, secrets));
    (!safe.is_empty()).then_some(safe)
}

fn log_notify_err(employee_id: &str, err: &dyn std::fmt::Display) {
    let safe = sanitize_single_line_display(&redact_text(&err.to_string(), &[]));
    eprintln!(
        "org-office-sessions: warning: failed to notify manager for recovery_required agent {employee_id}: {safe}"
    );
}
