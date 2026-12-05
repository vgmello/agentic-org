//! Installing a spawned session: pre-pump isolation checks, pump thread, shutdown aborts.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use org_proto::sessions::{SessionState, SessionView};
use org_proto::{ApiError, ErrorCode};

use crate::credentials::rfc3339_now;
use crate::pump::{run_pump, PumpCommand, PumpContext, SessionRuntimeState};

use super::reap::{reap_live_handle, ReapMode};
use super::registry_guards::STOPPED_WHILE_STARTING;
use super::sandbox_runner::{SandboxPlan, SandboxVerifyContext};
use super::spec::build_initial_runtime_state;
use super::{
    is_admissions_closed, LiveSessionHandle, PreparedSessionLaunch, SessionManager, StartSlotGuard,
};

impl SessionManager {
    /// Installs a spawned session. Takes the start slot so registering the handle and
    /// releasing the slot happen in one `registry` critical section (`TASK-190`).
    pub(super) fn install_live_session(
        &self,
        prepared: PreparedSessionLaunch,
        slot: StartSlotGuard<'_>,
    ) -> Result<SessionView, ApiError> {
        let runtime_state = Arc::new(Mutex::new(build_initial_runtime_state(
            self.office.info().office_id.clone(),
            self.config.stall_timeout,
            self.config.stall_warning_after,
            &prepared,
        )));
        let (tx, rx) = mpsc::channel();
        let (pump_ctx, pre_pump_meta, handoff) =
            self.decompose_prepared_launch(prepared, &runtime_state, &tx);
        let ready = ensure_pre_pump_isolation(
            self,
            &handoff.emp_id,
            handoff.spawned,
            handoff.session,
            pump_ctx,
            pre_pump_meta,
        )?;
        // Record session start BEFORE spawning the pump thread (`StartSlotGuard` guarantees no
        // prior pump is active and the new pump thread has not started yet), so `record_session_started`
        // can never race with Turn 1 `on_turn_started` or `Usage` updates (`TASK-136` Pass 3).
        self.telemetry.record_session_started(
            &handoff.emp_id,
            runtime_state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .runtime_id
                .as_deref(),
            handoff.active_model.as_deref(),
            handoff.active_effort.as_deref(),
        );
        // Carry-over parts are turns the pump sends first: counted so the session stays busy.
        if let Some(carryover) = ready.pump_ctx.carryover.as_ref() {
            let mut st = runtime_state.lock().unwrap_or_else(|p| p.into_inner());
            st.queued_turns = st.queued_turns.saturating_add(carryover.parts.len() as _);
        }
        // Enqueue the initial turn BEFORE starting the pump thread so `run_pump` always sees
        // Turn 1 immediately upon `Ready` without transitioning `Starting -> Idle` prematurely.
        if !handoff.objective.is_empty() || !handoff.attachment_ids.is_empty() {
            let _ = crate::pump::queue_turn_with_attachments(
                &runtime_state,
                &tx,
                crate::pump::QueuedTurn::new(handoff.objective, handoff.attachment_ids)
                    .for_task(ready.pump_ctx.task_ref.as_deref()),
            );
        }
        let thread = spawn_pump_thread(
            self,
            &handoff.emp_id,
            ready.spawned,
            ready.session,
            rx,
            ready.pump_ctx,
            ready.meta,
        )?;
        let (view, run_id) = {
            let st = runtime_state.lock().unwrap_or_else(|p| p.into_inner());
            (st.to_view(), st.run_id.clone())
        };
        let emp_id = handoff.emp_id.clone();
        register_live_session_or_abort(
            self,
            handoff.emp_id,
            handoff.start_stop_epoch,
            slot,
            LiveSessionHandle {
                state: runtime_state,
                tx,
                thread: Some(thread),
                connection_id: handoff.connection_id,
                auth_mode: handoff.auth_mode,
                route_digest: handoff.route_digest,
                oauth_expires_at_ms: handoff.oauth_expires_at_ms,
                workspace: handoff.workspace_arg,
                active_permit: handoff.active_permit,
                supports_mid_turn: handoff.supports_mid_turn,
                sandbox_plan: handoff.sandbox_plan,
                partition: handoff.partition,
                active_model: handoff.active_model,
                active_effort: handoff.active_effort,
                pinned_override: handoff.turn_override,
            },
        )?;
        org_observability::emit(
            org_observability::Event::SessionStart,
            &emp_id,
            run_id.as_deref(),
            "started",
        );
        Ok(view)
    }

    fn decompose_prepared_launch(
        &self,
        prepared: PreparedSessionLaunch,
        runtime_state: &Arc<Mutex<SessionRuntimeState>>,
        tx: &Sender<PumpCommand>,
    ) -> (PumpContext, PrePumpHandleMeta, LaunchInstallHandoff) {
        let PreparedSessionLaunch {
            emp_id,
            run_id,
            runtime,
            supports_mid_turn,
            model_supports_vision,
            sandbox_plan,
            connection_id,
            auth_mode,
            requested_resume_session_id,
            route_digest,
            oauth_expires_at_ms,
            oauth_token_fp,
            oauth_refresh_attempted,
            workspace_arg,
            permit,
            task_ref,
            tried_connections,
            start_stop_epoch,
            partition,
            active_model,
            active_effort,
            turn_override,
            attachments_root,
            binding_file,
            materialized_credential_cleanup,
            vault_redaction_secrets,
            objective,
            attachment_ids,
            spawned,
            session,
            lifecycle,
            carryover,
            ..
        } = prepared;
        let active_permit = Arc::new(Mutex::new(permit));
        let hooks = self.build_pump_hooks(
            &emp_id,
            route_digest.clone(),
            oauth_expires_at_ms,
            sandbox_plan.clone(),
            partition.is_some(),
            turn_override.clone(),
        );
        let child_pid = self.hibernation.live_pid(&emp_id);
        let rss_sampler = Arc::clone(&self.config.resource_limits.memory_sampler);
        let pump_telemetry = crate::telemetry::PumpTelemetry {
            collector: Arc::clone(&self.telemetry),
            sample_rss: Arc::new(move |pid| rss_sampler.process_tree_rss_bytes(pid)),
            child_pid,
            active_model: active_model.clone(),
            active_effort: active_effort.clone(),
        };
        let pump_ctx = PumpContext {
            employee_id: emp_id.clone(),
            run_id,
            runtime,
            supports_mid_turn,
            connection_id: connection_id.clone(),
            auth_mode,
            requested_resume_session_id,
            active_permit: Arc::clone(&active_permit),
            workspace: workspace_arg.clone(),
            task_ref,
            tried_connections,
            oauth_refresh_attempted,
            oauth_expires_at_ms,
            oauth_token_fp,
            store: self.store.clone(),
            bindings: self.bindings.clone(),
            state: Arc::clone(runtime_state),
            stop_plan: lifecycle.stop,
            cleanup_paths: lifecycle.cleanup_after_exit,
            binding_file,
            materialized_credential_cleanup,
            vault_redaction_secrets,
            hooks,
            // The epoch at slot reservation: a stop accepted or refused since then abandons any
            // failover of this run (`TASK-190`).
            stop_epoch: start_stop_epoch,
            partition: partition.clone().map(|key| {
                crate::partition::PartitionHandle::new(self.partitions.clone(), emp_id.clone(), key)
            }),
            stream: Some(crate::stream_hub::StreamPublisher::new(
                self.stream_hub.clone(),
                crate::stream_hub::SessionStreamKey {
                    org_id: self.office.info().org_id.clone(),
                    employee_id: emp_id.clone(),
                    partition: partition.as_ref().map(|key| key.as_str().to_owned()),
                },
            )),
            attachments_root,
            model_supports_vision,
            attachment_resolver: Arc::clone(&self.attachment_resolver),
            turn_override: turn_override.clone(),
            telemetry: Some(pump_telemetry),
            carryover,
            approval_timeout: self.config.approval_timeout,
        };
        let pre_pump_meta = PrePumpHandleMeta {
            tx: tx.clone(),
            state: Arc::clone(runtime_state),
            connection_id: connection_id.clone(),
            auth_mode,
            route_digest: route_digest.clone(),
            oauth_expires_at_ms,
            workspace: workspace_arg.clone(),
            active_permit: Arc::clone(&active_permit),
            supports_mid_turn,
            sandbox_plan: sandbox_plan.clone(),
            partition: partition.clone(),
            active_model: active_model.clone(),
            active_effort: active_effort.clone(),
            pinned_override: turn_override.clone(),
        };
        let handoff = LaunchInstallHandoff {
            emp_id,
            start_stop_epoch,
            connection_id,
            auth_mode,
            route_digest,
            oauth_expires_at_ms,
            workspace_arg,
            active_permit,
            supports_mid_turn,
            sandbox_plan,
            partition,
            active_model,
            active_effort,
            turn_override,
            objective,
            attachment_ids,
            spawned,
            session,
        };
        (pump_ctx, pre_pump_meta, handoff)
    }
}

struct LaunchInstallHandoff {
    emp_id: String,
    start_stop_epoch: u64,
    connection_id: Option<String>,
    auth_mode: Option<org_office::organization_family::records::ProviderAuthMode>,
    route_digest: String,
    oauth_expires_at_ms: Option<u64>,
    workspace_arg: Option<String>,
    active_permit: Arc<Mutex<Option<(String, u64)>>>,
    supports_mid_turn: bool,
    sandbox_plan: SandboxPlan,
    partition: Option<crate::partition::PartitionKey>,
    active_model: Option<String>,
    active_effort: Option<String>,
    turn_override: crate::router::TurnModelOverride,
    objective: String,
    attachment_ids: Vec<String>,
    spawned: org_supervise::Spawned,
    session: Box<dyn org_agent_runtime::Session>,
}

pub(crate) struct PrePumpHandleMeta {
    pub(crate) tx: Sender<PumpCommand>,
    pub(crate) state: Arc<Mutex<SessionRuntimeState>>,
    pub(crate) connection_id: Option<String>,
    pub(crate) auth_mode: Option<org_office::organization_family::records::ProviderAuthMode>,
    pub(crate) route_digest: String,
    pub(crate) oauth_expires_at_ms: Option<u64>,
    pub(crate) workspace: Option<String>,
    pub(crate) active_permit: Arc<Mutex<Option<(String, u64)>>>,
    pub(crate) supports_mid_turn: bool,
    pub(crate) sandbox_plan: SandboxPlan,
    pub(crate) partition: Option<crate::partition::PartitionKey>,
    pub(crate) active_model: Option<String>,
    pub(crate) active_effort: Option<String>,
    pub(crate) pinned_override: crate::router::TurnModelOverride,
}

pub(super) struct VerifiedPrePump {
    pub(super) spawned: org_supervise::Spawned,
    pub(super) session: Box<dyn org_agent_runtime::Session>,
    pub(super) pump_ctx: PumpContext,
    pub(super) meta: PrePumpHandleMeta,
}

pub(super) fn ensure_pre_pump_isolation(
    mgr: &SessionManager,
    emp_id: &str,
    spawned: org_supervise::Spawned,
    mut session: Box<dyn org_agent_runtime::Session>,
    pump_ctx: PumpContext,
    meta: PrePumpHandleMeta,
) -> Result<VerifiedPrePump, ApiError> {
    let active_employees = mgr.active_or_starting_employee_ids();
    let verify_err = mgr
        .sandbox_runner
        .verify_before_spawn(
            &SandboxVerifyContext {
                office: &mgr.office,
                employee_id: emp_id,
                active_employees: &active_employees,
            },
            &meta.sandbox_plan,
        )
        .err();
    let shutting_down = is_admissions_closed(mgr);
    if !shutting_down && verify_err.is_none() {
        return Ok(VerifiedPrePump {
            spawned,
            session,
            pump_ctx,
            meta,
        });
    }
    let cleanup_verified = abort_pre_pump_shutdown(
        mgr,
        emp_id,
        spawned,
        &mut session,
        &pump_ctx,
        &meta.active_permit,
    );
    if !cleanup_verified && !shutting_down {
        install_unrecovered_pre_pump_handle(mgr, emp_id, meta);
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "could not verify teardown of aborted sandboxed session `{emp_id}`; resolve recovery first"
            ),
        ));
    }
    Err(match (shutting_down, verify_err) {
        (false, Some(err)) => err,
        _ => ApiError::new(
            ErrorCode::Unavailable,
            "office session manager is shutting down",
        ),
    })
}

pub(crate) fn install_unrecovered_pre_pump_handle(
    mgr: &SessionManager,
    emp_id: &str,
    meta: PrePumpHandleMeta,
) {
    let (run_id, session_id, runtime_session_id, view) = {
        let mut st = meta.state.lock().unwrap_or_else(|p| p.into_inner());
        st.recovery_required = true;
        st.state = SessionState::RecoveryRequired;
        (
            st.run_id.clone(),
            st.session_id.clone(),
            st.runtime_session_id.clone(),
            st.to_view(),
        )
    };
    let reason = view.last_error.clone();
    mgr.last_states
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(emp_id.to_owned(), view);
    let freshly_entered = mgr
        .store
        .persist_recovery_required_with_reason(
            emp_id,
            run_id.as_deref(),
            session_id.as_deref(),
            runtime_session_id.as_deref(),
            reason.as_deref(),
        )
        .unwrap_or(false);
    // Check admissions under the same `registry` lock that inserts, so a drain or shutdown that
    // starts in between can never miss this handle (Pass 6).
    {
        let mut reg = mgr.registry.lock().unwrap_or_else(|p| p.into_inner());
        if !(reg.draining || reg.shutting_down) {
            let handle = LiveSessionHandle {
                state: meta.state,
                tx: meta.tx,
                thread: None,
                connection_id: meta.connection_id,
                auth_mode: meta.auth_mode,
                route_digest: meta.route_digest,
                oauth_expires_at_ms: meta.oauth_expires_at_ms,
                workspace: meta.workspace,
                active_permit: meta.active_permit,
                supports_mid_turn: meta.supports_mid_turn,
                sandbox_plan: meta.sandbox_plan,
                partition: meta.partition,
                active_model: meta.active_model,
                active_effort: meta.active_effort,
                pinned_override: meta.pinned_override,
            };
            reg.live.insert(emp_id.to_owned(), handle);
        }
    }
    if freshly_entered {
        mgr.on_recovery_required_entered(emp_id, reason.as_deref(), true);
    }
}

pub(super) fn spawn_pump_thread(
    mgr: &SessionManager,
    emp_id: &str,
    spawned: org_supervise::Spawned,
    session: Box<dyn org_agent_runtime::Session>,
    rx: mpsc::Receiver<PumpCommand>,
    pump_ctx: PumpContext,
    meta: PrePumpHandleMeta,
) -> Result<JoinHandle<()>, ApiError> {
    let thread_name = format!("org-session-{}", &emp_id[..emp_id.len().min(8)]);
    let payload = Arc::new(Mutex::new(Some((spawned, session, rx, pump_ctx))));
    let worker_payload = Arc::clone(&payload);
    match thread::Builder::new().name(thread_name).spawn(move || {
        let Some((spawned, session, rx, pump_ctx)) = worker_payload
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        else {
            return;
        };
        run_pump(spawned, session, rx, pump_ctx);
    }) {
        Ok(handle) => Ok(handle),
        Err(_) => {
            let cleanup_verified = if let Some((spawned, mut session, _rx, pump_ctx)) =
                payload.lock().unwrap_or_else(|p| p.into_inner()).take()
            {
                crate::pump::finalize_child(
                    spawned.child,
                    spawned.stdin,
                    &mut session,
                    &pump_ctx,
                    org_supervise::StopMode::Graceful,
                    false,
                )
            } else {
                mgr.bindings.revoke(emp_id, None);
                false
            };
            if let Some((pid, _)) = meta
                .active_permit
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                if cleanup_verified {
                    crate::router::release_turn_permit_any(
                        &mgr.office,
                        mgr.config.hq_permits.as_deref(),
                        &pid,
                    );
                } else {
                    let _ = mgr.office.mark_turn_permit_release_pending(&pid);
                }
            }
            if !cleanup_verified {
                install_unrecovered_pre_pump_handle(mgr, emp_id, meta);
            }
            Err(ApiError::new(
                ErrorCode::Unavailable,
                "could not start session pump thread",
            ))
        }
    }
}

pub(super) fn abort_pre_pump_shutdown(
    mgr: &SessionManager,
    emp_id: &str,
    spawned: org_supervise::Spawned,
    session: &mut Box<dyn org_agent_runtime::Session>,
    pump_ctx: &PumpContext,
    active_permit: &Arc<Mutex<Option<(String, u64)>>>,
) -> bool {
    let cleanup_verified = crate::pump::finalize_child(
        spawned.child,
        spawned.stdin,
        session,
        pump_ctx,
        org_supervise::StopMode::Graceful,
        false,
    );
    if let Some((pid, _)) = active_permit
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    {
        if cleanup_verified {
            crate::router::release_turn_permit_any(
                &mgr.office,
                mgr.config.hq_permits.as_deref(),
                &pid,
            );
        } else {
            let _ = mgr.office.mark_turn_permit_release_pending(&pid);
        }
    }
    let (session_id, view) = {
        let st = pump_ctx.state.lock().unwrap_or_else(|p| p.into_inner());
        (st.session_id.clone(), st.to_view())
    };
    let reason = view.last_error.clone();
    record_aborted_view(mgr, emp_id, view);
    if !cleanup_verified {
        mgr.persist_and_notify_recovery_required(
            emp_id,
            Some(&pump_ctx.run_id),
            session_id.as_deref(),
            None,
            reason
                .as_deref()
                .or(Some("child process cleanup could not be verified")),
            false,
        );
    }
    let _ = persist_shutdown_cancellation(mgr, emp_id, &pump_ctx.run_id, !cleanup_verified);
    cleanup_verified
}

/// Records the final view of a launch aborted during drain or shutdown, so `idle_view_for` never
/// reports a stale view from before the drain (`stop_all`).
fn record_aborted_view(mgr: &SessionManager, emp_id: &str, view: SessionView) {
    mgr.last_states
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(emp_id.to_owned(), view);
}

/// Registers a started handle, or tears it down when admissions closed, a sandboxed sibling
/// raced in unmasked, or an explicit stop (pause, offboard, owner stop) was accepted or
/// refused since the start slot was reserved (`stop_epoch` moved, `TASK-190`). The epoch check,
/// the insert and the slot release are one `registry` critical section, so a stop either sees
/// the live handle or makes this registration abort; on abort the slot is held through the reap.
pub(super) fn register_live_session_or_abort(
    mgr: &SessionManager,
    emp_id: String,
    start_stop_epoch: u64,
    slot: StartSlotGuard<'_>,
    mut handle: LiveSessionHandle,
) -> Result<(), ApiError> {
    let plan_stale_on_disk =
        mgr.sandbox_runner
            .is_plan_stale(&mgr.office, &emp_id, &handle.sandbox_plan);
    let mut reg = mgr.registry.lock().unwrap_or_else(|p| p.into_inner());
    let sandbox_raced_unmasked = plan_stale_on_disk
        || handle.sandbox_plan.has_unmasked_sibling(
            &emp_id,
            reg.live
                .keys()
                .chain(reg.starting.iter())
                .map(String::as_str),
        );
    let stopped_mid_start = reg.stop_epoch(&emp_id) != start_stop_epoch;
    if reg.draining || reg.shutting_down || sandbox_raced_unmasked || stopped_mid_start {
        let shutting_down = reg.draining || reg.shutting_down;
        drop(reg);
        if (sandbox_raced_unmasked || stopped_mid_start) && !shutting_down {
            let (reason, refusal) = if stopped_mid_start {
                ("explicit_stop_during_start", STOPPED_WHILE_STARTING)
            } else {
                (
                    "sandbox_sibling_race_abort",
                    "a newly started sibling agent was not masked in this sandbox; retry launch",
                )
            };
            reap_live_handle(
                mgr,
                &emp_id,
                handle,
                Some(reason),
                ReapMode::FailClosedRestore {
                    conflict_message: format!(
                        "could not verify teardown of aborted session `{emp_id}`; resolve recovery first"
                    ),
                },
            )?;
            drop(slot);
            return Err(ApiError::new(ErrorCode::Conflict, refusal));
        }
        if let Some(thread) = handle.thread.take() {
            let _ = abort_post_spawn_shutdown(
                mgr,
                &emp_id,
                handle.tx,
                thread,
                &handle.state,
                &handle.active_permit,
            );
        }
        return Err(ApiError::new(
            ErrorCode::Unavailable,
            "office session manager is shutting down",
        ));
    }
    reg.live.insert(emp_id, handle);
    slot.release_locked(&mut reg);
    Ok(())
}

pub(super) fn abort_post_spawn_shutdown(
    mgr: &SessionManager,
    emp_id: &str,
    tx: Sender<PumpCommand>,
    thread: JoinHandle<()>,
    runtime_state: &Arc<Mutex<SessionRuntimeState>>,
    active_permit: &Arc<Mutex<Option<(String, u64)>>>,
) -> ApiError {
    mgr.bindings.revoke(emp_id, None);
    let _ = tx.send(PumpCommand::Stop {
        reason: "office shutdown".into(),
    });
    let joined_ok = thread.join().is_ok();
    let (cancelled_run_id, recovery_required, view, cleared_approvals) = {
        let mut st = runtime_state.lock().unwrap_or_else(|p| p.into_inner());
        let cleared_approvals = !st.pending_approvals.is_empty();
        st.pending_approvals.clear();
        let recovery_required =
            !joined_ok || st.recovery_required || st.state == SessionState::RecoveryRequired;
        if recovery_required {
            st.recovery_required = true;
            st.state = SessionState::RecoveryRequired;
        }
        (
            st.run_id.clone(),
            recovery_required,
            st.to_view(),
            cleared_approvals,
        )
    };
    if cleared_approvals {
        mgr.notify_approval_changed();
    }
    let reason = view.last_error.clone();
    record_aborted_view(mgr, emp_id, view);
    if let Some((pid, _)) = active_permit
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    {
        // If `run_pump` did not finish cleanly to take the permit itself, fail closed (`AE-07`).
        let _ = mgr.office.mark_turn_permit_release_pending(&pid);
    }
    if recovery_required {
        mgr.persist_and_notify_recovery_required(
            emp_id,
            cancelled_run_id.as_deref(),
            None,
            None,
            reason.as_deref(),
            false,
        );
    }
    if let Some(cancelled_run_id) = cancelled_run_id {
        return persist_shutdown_cancellation(mgr, emp_id, &cancelled_run_id, recovery_required);
    }
    ApiError::new(
        ErrorCode::Unavailable,
        "office session manager is shutting down",
    )
}

pub(super) fn persist_shutdown_cancellation(
    mgr: &SessionManager,
    emp_id: &str,
    run_id: &str,
    recovery_required: bool,
) -> ApiError {
    if let Err(io_err) = mgr.store.update_active_turn(emp_id, |rec| {
        if rec.run_id == run_id {
            rec.active = false;
            if recovery_required {
                rec.recovery_required = true;
            }
            rec.updated_at = rfc3339_now();
        }
    }) {
        eprintln!(
            "org-office-sessions: error: failed to persist shutdown cancellation for {emp_id}: {io_err}"
        );
        return ApiError::new(
            ErrorCode::StorageError,
            "could not persist session shutdown cancellation",
        );
    }
    ApiError::new(
        ErrorCode::Unavailable,
        "office session manager is shutting down",
    )
}
