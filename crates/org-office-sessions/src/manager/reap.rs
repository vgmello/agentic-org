//! The single fail-closed teardown choke-point for a removed live session handle (`AE-07`,
//! `TASK-166`, rules §2): stop, crash, timeout, pre-pump abort, sibling refresh, recovery clear,
//! pool failover and shutdown all reap through [`reap_live_handle`].

use std::sync::{Arc, Mutex};

use org_proto::sessions::SessionState;
use org_proto::{ApiError, ErrorCode};

use crate::credentials::rfc3339_now;
use crate::pump::{PumpCommand, SessionRuntimeState};

use super::{spawn_bg_worker_reserved, LiveSessionHandle, SessionManager, StartSlotGuard};

/// The conversation a reaped idle session leaves for its partition's next cold start.
pub(crate) struct SavedResume {
    partition: String,
    entry: crate::recovery::SessionAffinityEntry,
    stop_epoch: u64,
    reset_epoch: u64,
}

impl SavedResume {
    fn from_snapshot(
        reg: &super::SessionRegistry,
        emp: &str,
        partition: String,
        entry: crate::recovery::SessionAffinityEntry,
    ) -> Self {
        Self {
            stop_epoch: reg.stop_epoch(emp),
            reset_epoch: reg.partition_reset_epoch(emp, &partition),
            partition,
            entry,
        }
    }

    #[cfg(test)]
    pub(crate) fn snapshot_for_test(
        reg: &super::SessionRegistry,
        emp: &str,
        partition: &str,
        entry: crate::recovery::SessionAffinityEntry,
    ) -> Self {
        Self::from_snapshot(reg, emp, partition.to_owned(), entry)
    }

    /// What an idle `handle` leaves to resume; `None` when its runtime is unknown.
    pub(super) fn of(
        handle: &LiveSessionHandle,
        st: &SessionRuntimeState,
        reg: &super::SessionRegistry,
        emp: &str,
    ) -> Option<Self> {
        let partition = handle
            .partition
            .as_ref()
            .map(|k| k.as_str().to_owned())
            .unwrap_or_default();
        Some(Self::from_snapshot(
            reg,
            emp,
            partition,
            crate::recovery::SessionAffinityEntry {
                runtime_session_id: st.runtime_session_id.clone().unwrap_or_default(),
                runtime_id: st.runtime_id.clone()?,
                connection_id: handle.connection_id.clone(),
                auth_mode: handle.auth_mode,
                workspace: st.workspace_spec.clone(),
                spec_hash: st.spec_hash.clone(),
                recorded_at: rfc3339_now(),
            },
        ))
    }

    /// Persists the conversation of `emp` unless it has no ID or an explicit stop came after
    /// the reap began. Returns whether it was saved.
    pub(crate) fn save(
        mut self,
        mgr: &SessionManager,
        emp: &str,
        reaped_rsid: Option<String>,
    ) -> bool {
        if self.entry.runtime_session_id.is_empty() {
            self.entry.runtime_session_id = reaped_rsid.unwrap_or_default();
        }
        if self.entry.runtime_session_id.is_empty() {
            return false;
        }
        // Check and write under the registry lock: a stop or partition reset takes it to bump
        // its epoch before clearing the store, so it cannot land between the two.
        let reg = mgr.registry.lock().unwrap_or_else(|p| p.into_inner());
        reg.stop_epoch(emp) == self.stop_epoch
            && reg.partition_reset_epoch(emp, &self.partition) == self.reset_epoch
            && mgr
                .store
                .save_resumable_session(emp, &self.partition, self.entry)
                .is_ok()
    }
}

pub(crate) struct ReapedHandle {
    pub(crate) view: org_proto::sessions::SessionView,
    pub(crate) permit_released: bool,
}

pub(crate) enum ReapMode {
    /// Normal start/stop/recycle/sibling-reap: restore unrecovered handle into `reg.live`
    /// (preserving `sandbox_plan` with `thread: None`) and return `Err(Conflict)`.
    FailClosedRestore { conflict_message: String },
    /// Daemon `stop_all` / `shutdown` drain: persist durable `recovery_required = true` and mark
    /// permit `release_pending`, but do not re-insert into `reg.live` so shutdown converges.
    ShutdownDrain,
}

/// Single fail-closed choke-point for stopping/joining any removed `LiveSessionHandle`.
///
/// Caller MUST hold `StartSlotGuard` for `employee_id` across this call when operating under
/// `ReapMode::FailClosedRestore` so no concurrent launch can race while teardown is verified
/// (`AE-07`, `TASK-166`).
pub(crate) fn reap_live_handle(
    mgr: &SessionManager,
    employee_id: &str,
    mut handle: LiveSessionHandle,
    stop_reason: Option<&str>,
    mode: ReapMode,
) -> Result<ReapedHandle, ApiError> {
    mgr.bindings.revoke(employee_id, None);
    mgr.hibernation.clear_live_tracking(employee_id);
    if let Some(reason) = stop_reason {
        let _ = handle.tx.send(PumpCommand::Stop {
            reason: reason.to_owned(),
        });
    }
    let joined_ok = handle
        .thread
        .take()
        .is_none_or(|thread| thread.join().is_ok());
    let (needs_recovery, run_id, session_id, runtime_session_id, view, cleared_approvals) = {
        let mut st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
        let cleared_approvals = !st.pending_approvals.is_empty();
        st.pending_approvals.clear();
        st.watchdog.clear_stall_warning();
        let needs_recovery =
            !joined_ok || st.recovery_required || st.state == SessionState::RecoveryRequired;
        if needs_recovery {
            st.recovery_required = true;
            st.state = SessionState::RecoveryRequired;
        }
        (
            needs_recovery,
            st.run_id.clone(),
            st.session_id.clone(),
            st.runtime_session_id.clone(),
            st.to_view(),
            cleared_approvals,
        )
    };
    org_observability::emit(
        org_observability::Event::SessionReap,
        employee_id,
        run_id.as_deref(),
        if needs_recovery {
            "recovery_required"
        } else {
            "stopped"
        },
    );
    if cleared_approvals {
        mgr.notify_approval_changed();
    }
    let mut permit_released = false;
    if let Some((pid, _)) = handle
        .active_permit
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    {
        if !needs_recovery {
            crate::router::release_turn_permit_any(
                &mgr.office,
                mgr.config.hq_permits.as_deref(),
                &pid,
            );
            permit_released = true;
        } else {
            let _ = mgr.office.mark_turn_permit_release_pending(&pid);
        }
    }
    mgr.last_states
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(employee_id.to_owned(), view.clone());
    // Only a shutdown drain leaves its turn's wakes for startup recovery to re-queue; a
    // deliberate stop, offboarding or hibernation creates no future wake (doc-88 StopAgent).
    if matches!(mode, ReapMode::FailClosedRestore { .. }) {
        let _ = mgr
            .store
            .update_active_turn(employee_id, |rec| rec.wakes.clear());
    }
    if needs_recovery {
        // Upsert durable recovery state even if `active-turn.v1.json` does not yet exist (`AE-07`).
        let freshly_entered = mgr
            .store
            .persist_recovery_required_with_reason(
                employee_id,
                run_id.as_deref(),
                session_id.as_deref(),
                runtime_session_id.as_deref(),
                view.last_error.as_deref(),
            )
            .unwrap_or(false);
        match mode {
            ReapMode::FailClosedRestore { conflict_message } => {
                // Teardown was NOT verified: restore the unrecovered handle into `reg.live`
                // (preserving `sandbox_plan`, with `thread: None`) before `StartSlotGuard`
                // drops so subsequent retries continue to fail closed until manual recovery clears it.
                mgr.registry
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .live
                    .insert(employee_id.to_owned(), handle);
                if freshly_entered {
                    mgr.on_recovery_required_entered(employee_id, view.last_error.as_deref(), true);
                }
                return Err(ApiError::new(ErrorCode::Conflict, conflict_message));
            }
            ReapMode::ShutdownDrain => {
                if freshly_entered {
                    mgr.on_recovery_required_entered(
                        employee_id,
                        view.last_error.as_deref(),
                        false,
                    );
                }
                return Ok(ReapedHandle {
                    view,
                    permit_released: false,
                });
            }
        }
    }
    Ok(ReapedHandle {
        view,
        permit_released,
    })
}

fn take_recyclable_idle_handle(
    mgr: &SessionManager,
    employee_id: &str,
    expected_run_id: &str,
    reason: &str,
    reserve_bg_spawn: bool,
) -> Option<(LiveSessionHandle, Option<SavedResume>)> {
    let mut reg = mgr.registry.lock().unwrap_or_else(|p| p.into_inner());
    if reg.draining || reg.shutting_down || reg.starting.contains(employee_id) {
        return None;
    }
    let still_recyclable = reg.live.get(employee_id).is_some_and(|handle| {
        let permit_free = handle
            .active_permit
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none();
        let st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
        st.run_id.as_deref() == Some(expected_run_id)
            && st.state == SessionState::Idle
            && !st.recovery_required
            && permit_free
    });
    if !still_recyclable {
        return None;
    }
    let handle = reg.live.remove(employee_id)?;
    let saved_resume = matches!(
        reason,
        "model_or_effort_changed" | "oauth_token_expiring" | "warm_route_stale"
    )
    .then(|| {
        let st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
        SavedResume::of(&handle, &st, &reg, employee_id)
    })
    .flatten();
    reg.starting.insert(employee_id.to_owned());
    if reserve_bg_spawn {
        reg.bg_workers.retain(|h| !h.is_finished());
        reg.bg_spawning += 1;
    }
    let _ = handle.tx.send(PumpCommand::Stop {
        reason: reason.to_owned(),
    });
    Some((handle, saved_resume))
}

/// Synchronously removes and reaps an idle, permit-free, matching-`run_id` warm handle under
/// `StartSlotGuard` so `reg.starting` is clear before returning (used during auto-pre-prepare
/// right before the assignee's synchronous launch so `enforce_sibling_isolation` never races).
pub(crate) fn recycle_stale_warm_handle_sync(
    mgr: &SessionManager,
    employee_id: &str,
    expected_run_id: &str,
    reason: &str,
) -> bool {
    let Some((old, saved_resume)) =
        take_recyclable_idle_handle(mgr, employee_id, expected_run_id, reason, false)
    else {
        return false;
    };
    let _start_guard = StartSlotGuard::new(&mgr.registry, employee_id.to_owned());
    let reaped = reap_live_handle(
        mgr,
        employee_id,
        old,
        None,
        ReapMode::FailClosedRestore {
            conflict_message: format!(
                "could not verify teardown of recycled warm session `{employee_id}`; resolve recovery first"
            ),
        },
    );
    match reaped {
        Ok(reaped) => {
            if let Some(saved) = saved_resume {
                saved.save(mgr, employee_id, reaped.view.runtime_session_id);
            }
            true
        }
        Err(_) => false,
    }
}

/// Removes an idle, permit-free, matching-`run_id` warm handle from `mgr.registry`, stops its
/// pump, reaps it fail-closed on a tracked background worker, and retries due wakes once
/// teardown is verified (`TASK-166`, `TASK-160`).
pub(crate) fn recycle_stale_warm_handle_in(
    mgr: &Arc<SessionManager>,
    employee_id: &str,
    expected_run_id: &str,
    reason: &str,
) -> bool {
    let Some((removed, saved_resume)) =
        take_recyclable_idle_handle(mgr, employee_id, expected_run_id, reason, true)
    else {
        return false;
    };
    let emp = employee_id.to_owned();
    let slot = Arc::new(Mutex::new(Some((removed, saved_resume))));
    let worker_slot = Arc::clone(&slot);
    let spawned = spawn_bg_worker_reserved(mgr, "org-warm-recycle", move |m| {
        let mut reaped_cleanly = true;
        {
            let _start_guard = StartSlotGuard::new(&m.registry, emp.clone());
            if let Some((old, saved_resume)) =
                worker_slot.lock().unwrap_or_else(|p| p.into_inner()).take()
            {
                match reap_live_handle(
                    &m,
                    &emp,
                    old,
                    None,
                    ReapMode::FailClosedRestore {
                        conflict_message: format!(
                            "could not verify teardown of recycled warm session `{emp}`; resolve recovery first"
                        ),
                    },
                ) {
                    Ok(reaped) => {
                        if let Some(saved) = saved_resume {
                            saved.save(&m, &emp, reaped.view.runtime_session_id);
                        }
                    }
                    Err(_) => {
                        reaped_cleanly = false;
                    }
                }
            }
        }
        if reaped_cleanly && !super::is_admissions_closed(&m) {
            m.process_due_wakes();
        }
    });
    if !spawned {
        let mut reg = mgr.registry.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((old, _)) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
            reg.live.insert(employee_id.to_owned(), old);
        }
        reg.starting.remove(employee_id);
        return false;
    }
    true
}
