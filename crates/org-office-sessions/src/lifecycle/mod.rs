//! Autonomous session lifecycle orchestration for `TASK-47` (`C6` required-ask suspend/resume,
//! `C8` peer-ask/handoff/mention/answer wake-ups with hourly limit & mutual-deadlock breaker,
//! `C10` always-available presence & human/task auto-start).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use org_office::directory::MemberRuntime;
use org_office::organization_family::records::{Employee, EmployeeKind, EmployeeStatus};
use org_proto::directory::{MemberPresence, RecipientPresence};

use crate::credentials::now_ms;
use crate::manager::{set_waiting_messages_count, SessionManager};
use crate::provenance::verified_sender_relation;
use crate::pump::PumpCommand;
use crate::wake::{PendingWakeItem, PendingWakeQueueRecord, WakeHoldReason, WakeKind, WakeOutcome};

mod asks;
mod drain;
mod hooks;
mod usage;
mod wake_backoff;
mod wake_queue;
mod wake_turn;

#[cfg(test)]
pub(crate) use crate::manager::recycle_stale_warm_handle_in;
#[cfg(test)]
pub(crate) use drain::{
    drain_into_live_pump_with_acquirer, drain_pending_wakes_into_live_pump_for_test,
    WarmPermitAcquirer,
};
use usage::flush_pending_usage;
pub(crate) use wake_backoff::WakeBackoff;

struct DispatchWakeGuard {
    set: Arc<Mutex<HashSet<String>>>,
    employee_id: String,
}

impl DispatchWakeGuard {
    fn try_acquire(set: &Arc<Mutex<HashSet<String>>>, employee_id: &str) -> Option<Self> {
        let mut guard = set.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(employee_id.to_owned()).then(|| Self {
            set: Arc::clone(set),
            employee_id: employee_id.to_owned(),
        })
    }
}

impl Drop for DispatchWakeGuard {
    fn drop(&mut self) {
        let mut guard = self.set.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(&self.employee_id);
    }
}

impl SessionManager {
    /// `true` while the office-wide hold, or a budget hold on the agent or on any of
    /// `task_refs`, blocks new autonomous turns for `employee_id`.
    fn is_budget_held_for(&self, employee_id: &str, task_refs: &[&str]) -> bool {
        let held = self
            .budget_hold
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some();
        held || wake_turn::office_budget_held(&self.office, employee_id, task_refs)
    }

    /// Enqueues or immediately dispatches an autonomous wake item for `target_employee_id`
    /// (`WAKE-1..7`, `AVAIL-1..6`, `LIVE-1..8`).
    pub fn enqueue_wake(&self, target_employee_id: &str, item: PendingWakeItem) -> WakeOutcome {
        match self.enqueue_wake_durable(target_employee_id, item) {
            Ok(outcome) => outcome,
            Err(err) => {
                eprintln!(
                    "org-office-sessions: warning: failed to enqueue wake for {target_employee_id}: {err}"
                );
                WakeOutcome::Ignored
            }
        }
    }

    /// Persists a wake item durably before dispatching, returning `Err` if durable persistence
    /// fails so cross-office wake relays never acknowledge an unpersisted wake (`TASK-52` #14).
    pub fn enqueue_wake_durable(
        &self,
        target_employee_id: &str,
        mut item: PendingWakeItem,
    ) -> Result<WakeOutcome, String> {
        let Some(employee) = self.load_agent_employee(target_employee_id) else {
            return Ok(WakeOutcome::Ignored);
        };
        if employee.status == EmployeeStatus::Inactive {
            self.on_agent_offboarded(target_employee_id);
            return Ok(WakeOutcome::Ignored);
        }
        self.enrich_wake_provenance(&employee, &mut item);
        {
            let _lock = self.employee_locks.lock(target_employee_id);
            let mut queue = self
                .store
                .read_pending_wakes(target_employee_id)
                .map_err(|e| format!("read pending wakes failed: {e}"))?
                .unwrap_or_else(|| PendingWakeQueueRecord::empty(target_employee_id));
            queue.push_dedup(item);
            let tokens = self.bindings.active_tokens();
            let refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
            self.store
                .write_pending_wakes_redacted(&queue, &refs)
                .map_err(|e| format!("write pending wakes failed: {e}"))?;
            set_waiting_messages_count(
                &self.waiting_messages,
                target_employee_id,
                queue.items.len(),
            );
        }
        Ok(self.process_due_wakes_for(target_employee_id))
    }

    /// Populates office-verified `sender_handle`, canonical `sender_name`/`sender_is_person`, and
    /// reporting-chain `sender_relation` badge (`doc-78`, `doc-101` §4C) unconditionally from
    /// office state so untrusted callers cannot forge provenance.
    fn enrich_wake_provenance(&self, target: &Employee, item: &mut PendingWakeItem) {
        let sender_emp = self.office.load_employee(&item.sender_id).ok().flatten();
        let supervisor = matches!(item.kind, WakeKind::Recovery | WakeKind::SandboxRefresh)
            && item.sender_relation.as_deref() == Some("office_supervisor");
        let relation = if supervisor {
            "office_supervisor"
        } else {
            verified_sender_relation(&self.office, target, &item.sender_id, sender_emp.as_ref())
        };
        if let Some(emp) = sender_emp.as_ref() {
            item.sender_name = emp.name.clone();
            item.sender_is_person = emp.kind == EmployeeKind::Person;
            item.sender_handle = (!emp.handle.is_empty()).then(|| emp.handle.clone());
        } else {
            item.sender_handle = None;
            if !supervisor {
                // Nothing vouches for what the caller claims: the raw ID is the name (as in
                // `turn_sender`), and only the owner counts as a person (a claimed person
                // would skip the hourly wake quota).
                item.sender_is_person = relation == "owner";
                item.sender_name = item.sender_id.clone();
            }
        }
        item.sender_relation = Some(relation.to_owned());
    }

    fn notify_live_pump_pending_wakes(&self, employee_id: &str) {
        let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(handle) = reg.live.get(employee_id).filter(|h| h.supports_mid_turn) {
            let _ = handle.tx.send(PumpCommand::NotifyPendingWakes);
        }
    }

    /// Wakes an idle agent on task assignment from either a person or another agent (`AVAIL-2`).
    pub fn on_task_assigned(
        &self,
        assignee_id: &str,
        actor_id: &str,
        actor_name: &str,
        actor_is_person: bool,
        task_id: &str,
        task_title: &str,
    ) -> WakeOutcome {
        self.on_task_assigned_with_attachments(
            assignee_id,
            actor_id,
            actor_name,
            actor_is_person,
            task_id,
            task_title,
            Vec::new(),
        )
    }

    /// Attachment-aware variant of [`Self::on_task_assigned`] threading lightweight attachment IDs
    /// bound to the task (`TASK-98.3` AC #6).
    #[expect(
        clippy::too_many_arguments,
        reason = "task assignment wake takes assignee, actor metadata, task key/title, and attachment ids"
    )]
    pub fn on_task_assigned_with_attachments(
        &self,
        assignee_id: &str,
        actor_id: &str,
        actor_name: &str,
        actor_is_person: bool,
        task_id: &str,
        task_title: &str,
        attachment_ids: Vec<String>,
    ) -> WakeOutcome {
        self.on_task_assigned_with_overrides(
            assignee_id,
            actor_id,
            actor_name,
            actor_is_person,
            task_id,
            task_title,
            attachment_ids,
            crate::router::TurnModelOverride::default(),
        )
    }

    /// Override-aware task assignment wake carrying validated per-task `model` and `effort`
    /// routing overrides (`TASK-136`).
    #[expect(
        clippy::too_many_arguments,
        reason = "task assignment wake takes assignee, actor metadata, task key/title, attachment ids, and model/effort overrides"
    )]
    pub fn on_task_assigned_with_overrides(
        &self,
        assignee_id: &str,
        actor_id: &str,
        actor_name: &str,
        actor_is_person: bool,
        task_id: &str,
        task_title: &str,
        attachment_ids: Vec<String>,
        turn_override: crate::router::TurnModelOverride,
    ) -> WakeOutcome {
        let item = PendingWakeItem {
            item_id: format!("task:{task_id}:{assignee_id}"),
            kind: WakeKind::TaskAssignment,
            sender_id: actor_id.to_owned(),
            sender_name: actor_name.to_owned(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: actor_is_person,
            conversation_id: None,
            source_id: task_id.to_owned(),
            summary: format!("Task `{task_id}` assigned to you: {task_title}"),
            attachment_ids,
            session_affinity: None,
            enqueued_at_ms: now_ms(),
            effort_override: turn_override.effort_str().map(str::to_owned),
            model_override: turn_override.model,
        };
        self.enqueue_wake(assignee_id, item)
    }

    /// Sets or clears an office-wide budget hold (`ASK-8`, `LIVE-3`). Clearing retries held starts.
    pub fn set_budget_hold(&self, reason: Option<String>) {
        let cleared = reason.is_none();
        *self.budget_hold.lock().unwrap_or_else(|p| p.into_inner()) = reason;
        if cleared {
            self.process_due_wakes();
        }
    }

    /// Returns `true` when an office-wide budget hold is currently active (`ADR-0024` d13).
    pub fn has_budget_hold(&self) -> bool {
        self.budget_hold
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    /// Retries any agents held on a budget hold after a raise, clear, extension, or reset (`L3`, `ASK-8`).
    pub fn retry_budget_held(&self) {
        self.process_due_wakes();
    }

    /// Called when a paused agent is resumed (`ADR-0030` d3).
    pub fn on_agent_resumed(&self, employee_id: &str) {
        let _ = self.process_due_wakes_for(employee_id);
    }

    /// Called when an agent is offboarded: discards pending starts & suspended state (`ADR-0030` d3).
    pub fn on_agent_offboarded(&self, employee_id: &str) {
        // Before any employee lock: ending the lease takes the outer lease lock.
        self.revoke_external_lease(employee_id, "offboarded");
        let _ = self.stop_session(employee_id, "offboarded");
        let _lock = self.employee_locks.lock(employee_id);
        self.open_required_asks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(employee_id);
        self.mid_turn_rates
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(employee_id);
        self.telemetry.remove_agent(employee_id);
        let _ = self.store.clear_pending_wakes(employee_id);
        let _ = self.store.clear_suspended_state(employee_id);
        let _ = self.store.clear_session_affinity(employee_id);
        set_waiting_messages_count(&self.waiting_messages, employee_id, 0);
    }

    /// Scans all session folders, flushes any deferred session usage, and retries any held resumes
    /// or due pending wakes (`ASK-6`, `LIVE-3`, `LIVE-4`).
    pub fn process_due_wakes(&self) {
        let Ok(ids) = self.store.list_employee_ids() else {
            return;
        };
        for emp_id in ids {
            let _ = flush_pending_usage(&self.office, &self.store, &emp_id);
            let _ = self.process_due_wakes_for(&emp_id);
        }
    }

    /// Flushes all deferred/overflow session usage across every known employee into office
    /// accounting (called on clean office shutdown after all live pumps have stopped). Returns
    /// the number of usage records still unpersisted after the flush attempt.
    pub fn flush_all_pending_usage(&self) -> usize {
        let Ok(ids) = self.store.list_employee_ids() else {
            return 0;
        };
        let mut remaining = 0usize;
        for emp_id in ids {
            let _ = flush_pending_usage(&self.office, &self.store, &emp_id);
            let overflow = self.store.pending_usage_overflow_count(&emp_id);
            let pending = self
                .store
                .read_pending_usage(&emp_id)
                .map(|v| v.len())
                .unwrap_or(0);
            if overflow > 0 || pending > 0 {
                remaining = remaining.saturating_add(overflow).saturating_add(pending);
                eprintln!(
                    "org-office-sessions: warning: {emp_id} still has {pending} pending and {overflow} overflow usage record(s) after shutdown flush"
                );
            }
        }
        remaining
    }

    /// Retries any held required-ask resume, mutual-deadlock breaker, or pending wake queue for `employee_id`.
    pub fn process_due_wakes_for(&self, employee_id: &str) -> WakeOutcome {
        if crate::manager::is_admissions_closed(self) {
            return WakeOutcome::Ignored;
        }
        let Some(employee) = self.load_agent_employee(employee_id) else {
            return WakeOutcome::Ignored;
        };
        if employee.status == EmployeeStatus::Inactive {
            self.on_agent_offboarded(employee_id);
            return WakeOutcome::Ignored;
        }
        self.time_out_required_asks(employee_id, now_ms());
        if let Ok(Some(susp)) = self.store.read_suspended_state(employee_id) {
            if !susp.pending_resume_answers.is_empty() {
                return self.try_resume_suspended(employee_id);
            }
            return self.try_dispatch_deadlock_breaker(&employee, susp);
        }
        self.try_dispatch_pending_queue(&employee)
    }

    /// Returns live runtime presence for `employee_id` (`ASK-4`, `AVAIL-4`, `AVAIL-5`).
    pub fn member_runtime_presence(&self, employee_id: &str) -> Option<MemberRuntime> {
        if let Some(live) = self.live_pump_presence(employee_id) {
            return Some(live);
        }
        if let Some(lease) = self
            .external_lease(employee_id)
            .filter(|l| l.is_active(now_ms()))
        {
            return Some(MemberRuntime {
                presence: MemberPresence::Busy,
                last_seen_at: Some(lease.approved_at),
                status: Some("External session".to_owned()),
                status_expires_at: Some(lease.expires_at),
                current_task_id: None,
            });
        }
        if let Ok(Some(susp)) = self.store.read_suspended_state(employee_id) {
            if susp.asks.is_empty() && susp.hold_reason == Some(WakeHoldReason::AdmissionRefused) {
                return Some(refused_wake_runtime(
                    susp.updated_at,
                    susp.hold_detail.as_deref(),
                ));
            }
            return Some(MemberRuntime {
                presence: MemberPresence::WaitingForAnswer,
                last_seen_at: Some(susp.suspended_since.clone()),
                status: Some(susp.waiting_status_line()),
                status_expires_at: None,
                current_task_id: None,
            });
        }
        if let Ok(Some(rec)) = self.store.read_active_turn(employee_id) {
            if rec.stall_locked || rec.recovery_required {
                let reason = if rec.stall_locked {
                    "Unable to run: stall-locked"
                } else {
                    "Unable to run: recovery required"
                };
                return Some(MemberRuntime {
                    presence: MemberPresence::UnableToRun,
                    last_seen_at: Some(rec.updated_at),
                    status: Some(reason.to_owned()),
                    status_expires_at: None,
                    current_task_id: None,
                });
            }
        }
        if let Ok(Some(queue)) = self.store.read_pending_wakes(employee_id) {
            if !queue.items.is_empty()
                && queue.hold_reason == Some(WakeHoldReason::AdmissionRefused)
            {
                return Some(refused_wake_runtime(
                    queue.updated_at,
                    queue.hold_detail.as_deref(),
                ));
            }
        }
        None
    }

    /// Computes `AVAIL-5` recipient presence summaries for a set of member IDs (agents + people).
    pub fn recipient_presence_for(&self, member_ids: &[String]) -> Vec<RecipientPresence> {
        let mut out = Vec::with_capacity(member_ids.len());
        for id in member_ids {
            let Ok(Some(emp)) = self.office.load_employee(id) else {
                continue;
            };
            let (presence, detail, away_since) = if emp.kind == EmployeeKind::Agent {
                if emp.status == EmployeeStatus::Paused {
                    (MemberPresence::Paused, Some("Paused".to_owned()), None)
                } else if let Some(rt) = self.member_runtime_presence(id) {
                    (rt.presence, rt.status, rt.last_seen_at)
                } else {
                    (MemberPresence::Available, None, None)
                }
            } else if let Some(rt) = self.office.member_runtime(id) {
                let away = (rt.presence == MemberPresence::Offline)
                    .then(|| rt.last_seen_at.clone())
                    .flatten();
                (rt.presence, rt.status, away)
            } else {
                (MemberPresence::Offline, Some("Away".to_owned()), None)
            };
            out.push(RecipientPresence {
                member_id: id.clone(),
                presence,
                detail,
                away_since,
            });
        }
        out
    }

    fn load_agent_employee(&self, employee_id: &str) -> Option<Employee> {
        if self
            .office
            .sync_status()
            .is_ok_and(|s| s.initial_snapshot_required)
        {
            return None;
        }
        let emp = self
            .office
            .load_employee(employee_id)
            .ok()
            .flatten()
            .filter(|e| e.kind == EmployeeKind::Agent)?;
        // Enforce placement at session admission so a sending office can never start a session
        // for an agent placed on a different office (`TASK-52` P6-#1).
        if self.office.is_multi_office().unwrap_or(false)
            && org_office::resolve_employee_office(&self.office, employee_id)
                .is_ok_and(|oid| oid != self.office.info().office_id)
        {
            return None;
        }
        Some(emp)
    }

    /// Whether `employee_id` has a live *managed* turn (starting, running or awaiting approval,
    /// or an unmanaged socket binding). An external lease is [`Self::has_active_external_lease`]:
    /// both block autonomous wakes, but only a managed turn can be taken over.
    pub(crate) fn has_active_managed_turn(&self, employee_id: &str) -> bool {
        let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        reg.has_active_managed_turn(&self.bindings, employee_id)
    }

    /// Returns `true` when `employee_id` has a starting/running/approval-waiting managed turn, an
    /// unmanaged socket binding, or an active external BYOA lease at `at_ms`.
    pub(crate) fn has_active_turn_or_lease_at(&self, employee_id: &str, at_ms: u64) -> bool {
        self.has_active_managed_turn(employee_id)
            || self.has_active_external_lease_at(employee_id, at_ms)
    }

    /// Returns `true` when `employee_id` has a starting/running/approval-waiting managed turn, an
    /// unmanaged socket binding, or an active external BYOA lease (`TASK-333.85`).
    pub fn has_active_turn_or_lease(&self, employee_id: &str) -> bool {
        self.has_active_turn_or_lease_at(employee_id, now_ms())
    }

    /// Runs `f` while holding the session registry lock if and only if `employee_id` has zero
    /// active build activity: no starting/running/waiting/stopping/recovery_required handle, no
    /// active permit, no queued turns or pending approvals, no active background tasks or pending
    /// background wakes, no unmanaged socket binding, and no active external BYOA lease
    /// (`TASK-333.86`). Callers MUST keep `f` O(1) (e.g. `renameat` staging) and never re-enter
    /// `SessionManager`.
    pub fn try_with_build_cache_idle<T>(
        &self,
        employee_id: &str,
        f: impl FnOnce() -> T,
    ) -> Option<T> {
        if self.has_active_external_lease(employee_id) {
            return None;
        }
        let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        if reg.starting.contains(employee_id) {
            return None;
        }
        if let Some(handle) = reg.live.get(employee_id) {
            let permit_busy = handle
                .active_permit
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_some();
            let st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
            let idle = !permit_busy
                && matches!(
                    st.state,
                    org_proto::sessions::SessionState::Idle
                        | org_proto::sessions::SessionState::Suspended
                        | org_proto::sessions::SessionState::Stopped
                )
                && st.queued_turns == 0
                && !st.recovery_required
                && st.pending_approvals.is_empty()
                && st.backgrounds.active_count() == 0
                && !st.backgrounds.has_pending_wakes();
            if !idle {
                return None;
            }
        } else if self.bindings.has_active(employee_id) {
            return None;
        }
        if self
            .external
            .cached(employee_id)
            .flatten()
            .is_some_and(|lease| lease.is_active(now_ms()))
        {
            return None;
        }
        Some(f())
    }

    fn live_pump_presence(&self, employee_id: &str) -> Option<MemberRuntime> {
        let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        let handle = reg.live.get(employee_id)?;
        let state = handle.state.lock().unwrap_or_else(|p| p.into_inner());
        let presence = org_proto::sessions::agent_presence(state.state, None);
        // Suspended and idle fall through to the durable checks, which carry the status line.
        if matches!(
            presence,
            MemberPresence::Available | MemberPresence::WaitingForAnswer
        ) {
            return None;
        }
        let stall_active = matches!(
            state.state,
            org_proto::sessions::SessionState::Running
                | org_proto::sessions::SessionState::Starting
        );
        let status = (stall_active && state.watchdog.is_stall_warning())
            .then(|| "Turn stalled (no runtime events)".to_owned());
        Some(MemberRuntime {
            presence,
            last_seen_at: state.suspended_since.clone(),
            status,
            status_expires_at: None,
            current_task_id: state.serving_task.clone(),
        })
    }
}

fn refused_wake_runtime(updated_at: String, detail: Option<&str>) -> MemberRuntime {
    let status = match detail {
        Some(reason) if !reason.trim().is_empty() => format!("Unable to run: {reason}"),
        _ => "Unable to run: wake refused".to_owned(),
    };
    MemberRuntime {
        presence: MemberPresence::UnableToRun,
        last_seen_at: Some(updated_at),
        status: Some(status),
        status_expires_at: None,
        current_task_id: None,
    }
}

/// Parks between retry scans. Unpark the thread after setting the shutdown flag.
pub fn spawn_wake_retry_loop(
    manager: Arc<SessionManager>,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    interval: Duration,
) -> Option<std::thread::JoinHandle<()>> {
    SessionManager::attach_self(&manager);
    let interval = interval.max(Duration::from_millis(50));
    std::thread::Builder::new()
        .name("org-wake-retry".into())
        .spawn(move || {
            let mut backoff = WakeBackoff::default();
            while !stopping.load(std::sync::atomic::Ordering::SeqCst) {
                manager.process_due_wakes_with_backoff(&mut backoff, now_ms());
                std::thread::park_timeout(interval);
            }
        })
        .ok()
}
