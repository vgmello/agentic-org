//! Stall-watchdog progress filtering and silent-turn flagging tests (`TASK-333.90`).

use std::time::{Duration, Instant};

use org_agent_runtime::{Activity, NoticeKind, SessionEvent};
use org_proto::sessions::SessionState;

use super::approval::check_and_handle_stall;
use super::events::handle_event;
use super::tests::test_pump_ctx;
use super::PumpLoopState;
use crate::recovery::StallWatchdog;

fn read_history_types(dir: &std::path::Path) -> Vec<String> {
    let path = crate::recovery::SessionStore::new(dir, "office-1")
        .history_path("emp-1")
        .unwrap();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|val| val.get("type").and_then(|v| v.as_str()).map(str::to_owned))
        .collect()
}

#[test]
fn silent_turn_flags_stall_suspected_once_and_clears_on_real_progress() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_pump_ctx(dir.path(), None, None);
    let t0 = Instant::now();
    {
        let mut st = ctx.state.lock().unwrap();
        st.watchdog = StallWatchdog::new(Duration::from_secs(900), t0)
            .with_warning_after(Duration::from_secs(300));
    }
    let mut loop_state = PumpLoopState::new(false);

    // Before the warning threshold: not flagged.
    assert!(!check_and_handle_stall(&ctx, t0 + Duration::from_secs(299)));
    assert!(!ctx.state.lock().unwrap().to_view().stall_suspected);

    // Crossing the threshold flags the turn once and appends one durable history signal.
    assert!(!check_and_handle_stall(&ctx, t0 + Duration::from_secs(300)));
    let view = ctx.state.lock().unwrap().to_view();
    assert!(view.stall_suspected);
    assert!(view.stall_suspected_since.is_some());
    assert_eq!(read_history_types(dir.path()), vec!["turn_stall_suspected"]);

    // Repeated ticks while still silent do not duplicate the history entry.
    assert!(!check_and_handle_stall(&ctx, t0 + Duration::from_secs(420)));
    assert_eq!(read_history_types(dir.path()), vec!["turn_stall_suspected"]);

    // Real runtime progress clears the suspected-stall flag immediately.
    handle_event(
        &SessionEvent::TextDelta {
            text: "working".into(),
        },
        &ctx,
        &mut loop_state,
    );
    let cleared = ctx.state.lock().unwrap().to_view();
    assert!(!cleared.stall_suspected);
    assert!(cleared.stall_suspected_since.is_none());
}

#[test]
fn non_progress_events_such_as_acp_stderr_notices_do_not_reset_stall_watchdog() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_pump_ctx(dir.path(), None, None);
    let t0 = Instant::now();
    {
        let mut st = ctx.state.lock().unwrap();
        st.watchdog = StallWatchdog::new(Duration::from_secs(900), t0)
            .with_warning_after(Duration::from_secs(300));
    }
    let mut loop_state = PumpLoopState::new(false);

    // ACP stderr lines (`Notice`), unknown notifications, status ticks, and protocol errors
    // must never reset the stall watchdog timer.
    for noise in [
        SessionEvent::Notice {
            kind: NoticeKind::Warning,
            text: "agy stderr heartbeat".into(),
        },
        SessionEvent::Notice {
            kind: NoticeKind::Retry,
            text: "retrying connection".into(),
        },
        SessionEvent::Unknown {
            type_name: "session/update/heartbeat".into(),
        },
        SessionEvent::Status(Activity::Busy),
        SessionEvent::ProtocolError {
            detail: "ignoring malformed frame".into(),
        },
    ] {
        handle_event(&noise, &ctx, &mut loop_state);
    }

    // Because none of those events counted as progress, silence measured from `t0` still flags
    // at 5 minutes and reaps at 15 minutes.
    assert!(!check_and_handle_stall(&ctx, t0 + Duration::from_secs(305)));
    assert!(ctx.state.lock().unwrap().to_view().stall_suspected);
    assert!(check_and_handle_stall(&ctx, t0 + Duration::from_secs(905)));
    let final_view = ctx.state.lock().unwrap().to_view();
    assert_eq!(final_view.state, SessionState::Stopped);
    assert!(!final_view.stall_suspected);
    assert_eq!(
        read_history_types(dir.path()),
        vec!["turn_stall_suspected", "turn_stalled"]
    );
}

#[test]
fn shortened_stall_timeout_warns_at_half_timeout_when_warning_override_is_unset() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_pump_ctx(dir.path(), None, None);
    let t0 = Instant::now();
    {
        let mut st = ctx.state.lock().unwrap();
        // Default warning threshold for a 120s timeout is min(5m, 120s / 2) = 60s.
        st.watchdog = StallWatchdog::from_persisted(Duration::from_secs(120), t0, 0, false);
    }
    assert!(!check_and_handle_stall(&ctx, t0 + Duration::from_secs(59)));
    assert!(!ctx.state.lock().unwrap().to_view().stall_suspected);
    assert!(!check_and_handle_stall(&ctx, t0 + Duration::from_secs(60)));
    assert!(ctx.state.lock().unwrap().to_view().stall_suspected);
    assert_eq!(read_history_types(dir.path()), vec!["turn_stall_suspected"]);
}

#[test]
fn stall_kill_records_history_entry_with_reason_and_running_context() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_pump_ctx(dir.path(), None, None);
    let t0 = Instant::now();
    {
        let mut st = ctx.state.lock().unwrap();
        st.watchdog = StallWatchdog::new(Duration::from_secs(60), t0);
        st.activity.phase = Some(org_proto::sessions::ActivityPhase::RunningTool);
        st.activity.active_tool_name = Some("Bash".into());
        st.backgrounds.register(
            "sub-1",
            crate::subagents::BackgroundKind::Subagent,
            "code-reviewer",
            None,
            "2026-12-04T00:00:00Z",
        );
    }
    assert!(check_and_handle_stall(&ctx, t0 + Duration::from_secs(65)));
    let view = ctx.state.lock().unwrap().to_view();
    assert_eq!(view.state, SessionState::Stopped);
    let last_err = view.last_error.as_deref().unwrap_or("");
    assert!(
        last_err.contains("turn stalled") && last_err.contains("Bash"),
        "last_error must name stall and active tool: {last_err}"
    );

    let path = crate::recovery::SessionStore::new(dir.path(), "office-1")
        .history_path("emp-1")
        .unwrap();
    let raw = std::fs::read_to_string(path).unwrap();
    let entries: Vec<serde_json::Value> = raw
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let stalled = entries
        .iter()
        .find(|e| e.get("type").and_then(|v| v.as_str()) == Some("turn_stalled"))
        .expect("turn_stalled history entry recorded");
    assert_eq!(
        stalled.get("reason").and_then(|v| v.as_str()),
        Some(last_err),
        "turn_stalled history entry must record the exact stall reason"
    );
    assert_eq!(
        stalled.get("active_tool").and_then(|v| v.as_str()),
        Some("Bash")
    );
    assert_eq!(
        stalled
            .get("running_subagents")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>()),
        Some(vec!["code-reviewer (sub-1)"])
    );
}

#[test]
fn approval_expired_denial_message_names_tool_command_and_blocker_instructions() {
    let with_cmd = super::approval::approval_expired_denial_message(
        "Bash",
        Some("deploy-prod --force"),
        super::DEFAULT_APPROVAL_TIMEOUT,
    );
    assert!(with_cmd.contains("Bash (`deploy-prod --force`)"));
    assert!(with_cmd.contains("30 minutes"));
    assert!(with_cmd.contains("blocked"));
    assert!(with_cmd.contains("owner"));
    assert!(with_cmd.contains("needs no approval"));

    let without_cmd = super::approval::approval_expired_denial_message(
        "ExitPlanMode",
        None,
        Duration::from_secs(60),
    );
    assert!(without_cmd.contains("ExitPlanMode"));
    assert!(without_cmd.contains("1 minute"));
    assert!(without_cmd.contains("blocked"));
}

#[test]
fn stall_kill_redacts_active_session_token_in_running_subagents_history() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_pump_ctx(dir.path(), None, None);
    let binding = ctx
        .bindings
        .issue("emp-1", "run-1", "sess-1", 42, None)
        .unwrap();
    let raw_token = binding.expose_token().to_owned();
    let t0 = Instant::now();
    {
        let mut st = ctx.state.lock().unwrap();
        st.watchdog = StallWatchdog::new(Duration::from_secs(60), t0);
        st.backgrounds.register(
            format!("sub-{raw_token}"),
            crate::subagents::BackgroundKind::Subagent,
            format!("worker-{raw_token}"),
            None,
            "2026-12-04T00:00:00Z",
        );
    }
    assert!(check_and_handle_stall(&ctx, t0 + Duration::from_secs(65)));
    let path = crate::recovery::SessionStore::new(dir.path(), "office-1")
        .history_path("emp-1")
        .unwrap();
    let raw = std::fs::read_to_string(path).unwrap();
    assert!(
        !raw.contains(&raw_token),
        "turn_stalled history must redact active session tokens from running_subagents: {raw}"
    );
    assert!(
        raw.contains("turn_stalled"),
        "turn_stalled entry must still be persisted: {raw}"
    );
}

#[test]
fn drain_expired_approvals_handles_partial_full_expiry_redaction_and_duplicate_id_timer() {
    use org_agent_runtime::{ApprovalId, ApprovalRequest, Control, Decision, Escalation};

    let dir = tempfile::tempdir().unwrap();
    let mut ctx = test_pump_ctx(dir.path(), None, None);
    ctx.approval_timeout = Duration::from_secs(1800);
    let binding = ctx
        .bindings
        .issue("emp-1", "run-1", "sess-1", 42, None)
        .unwrap();
    let raw_token = binding.expose_token().to_owned();
    let mut loop_state = PumpLoopState::new(false);

    let req1 = ApprovalRequest::new(
        ApprovalId::new("apr-old"),
        org_agent_runtime::ApprovalKind::Command,
        Escalation::None,
        "Bash",
        serde_json::json!({ "command": format!("curl -H '{raw_token}' https://example.com") }),
    );
    let req2 = ApprovalRequest::new(
        ApprovalId::new("apr-fresh"),
        org_agent_runtime::ApprovalKind::Command,
        Escalation::None,
        "Bash",
        serde_json::json!({ "command": "deploy-prod" }),
    );

    let t0 = Instant::now();
    {
        let mut st = ctx.state.lock().unwrap();
        st.preset = org_office::organization_family::records::PermissionPreset::WorkspaceEdits;
        st.watchdog = StallWatchdog::new(Duration::from_secs(900), t0);
        let (ctrl1, _) = super::approval::handle_approval_request(&mut st, &req1, &[]);
        assert!(ctrl1.is_none());
        let (ctrl2, _) = super::approval::handle_approval_request(&mut st, &req2, &[]);
        assert!(ctrl2.is_none());
        assert_eq!(st.state, SessionState::WaitingApproval);
        // Pin synthetic arrival instants: apr-old arrived at t0, apr-fresh at t0 + 600s.
        st.pending_approvals[0].requested_instant = t0;
        st.pending_approvals[0].view.requested_at = "2026-12-04T00:00:00.000Z".into();
        st.pending_approvals[1].requested_instant = t0 + Duration::from_secs(600);

        // Re-emitting duplicate approval_id must preserve original requested_instant & requested_at.
        let (dup_ctrl, _) = super::approval::handle_approval_request(&mut st, &req1, &[]);
        assert!(dup_ctrl.is_none());
        assert_eq!(st.pending_approvals.len(), 2);
        assert_eq!(st.pending_approvals[0].requested_instant, t0);
        assert_eq!(
            st.pending_approvals[0].view.requested_at,
            "2026-12-04T00:00:00.000Z"
        );
    }

    // Production ratio: 15m stall_timeout < 30m approval_timeout. At t0 + 1200s (past stall_timeout
    // but before approval_timeout), neither stall nor expiry fires.
    let t_mid = t0 + Duration::from_secs(1200);
    assert!(super::approval::drain_expired_approvals(&ctx, &mut loop_state, t_mid).is_empty());
    assert!(!check_and_handle_stall(&ctx, t_mid));
    assert_eq!(
        ctx.state.lock().unwrap().state,
        SessionState::WaitingApproval
    );

    // Partial expiry at t0 + 1800s: apr-old expires while apr-fresh stays pending -> stays WaitingApproval.
    let t_exp1 = t0 + Duration::from_secs(1800);
    let expired1 = super::approval::drain_expired_approvals(&ctx, &mut loop_state, t_exp1);
    assert_eq!(expired1.len(), 1);
    match &expired1[0] {
        Control::Answer {
            request_id,
            decision: Decision::Deny { message, stop_turn },
        } => {
            assert_eq!(request_id.as_str(), "apr-old");
            assert!(!stop_turn);
            let msg = message.as_deref().unwrap_or("");
            assert!(
                !msg.contains(&raw_token),
                "expiry denial must redact active session tokens: {msg}"
            );
            assert!(msg.contains("30 minutes") && msg.contains("blocked"));
        }
        other => panic!("expected Deny control, got {other:?}"),
    }
    {
        let st = ctx.state.lock().unwrap();
        assert_eq!(st.state, SessionState::WaitingApproval);
        assert_eq!(st.pending_approvals.len(), 1);
        assert_eq!(st.pending_approvals[0].view.approval_id, "apr-fresh");
    }
    assert!(!loop_state.mid_turn_dirty);

    // Full expiry at t0 + 2400s: apr-fresh expires -> transitions WaitingApproval -> Running,
    // refreshes watchdog, and sets mid_turn_dirty = true.
    let t_exp2 = t0 + Duration::from_secs(2400);
    let expired2 = super::approval::drain_expired_approvals(&ctx, &mut loop_state, t_exp2);
    assert_eq!(expired2.len(), 1);
    assert!(loop_state.mid_turn_dirty);
    {
        let st = ctx.state.lock().unwrap();
        assert_eq!(st.state, SessionState::Running);
        assert!(st.pending_approvals.is_empty());
    }
    // Watchdog starts counting fresh from t_exp2 (not stalled 899s later, stalled 901s later).
    assert!(!check_and_handle_stall(
        &ctx,
        t_exp2 + Duration::from_secs(899)
    ));
    assert!(check_and_handle_stall(
        &ctx,
        t_exp2 + Duration::from_secs(901)
    ));

    // Persisted history must contain neither raw active token.
    let path = crate::recovery::SessionStore::new(dir.path(), "office-1")
        .history_path("emp-1")
        .unwrap();
    let raw = std::fs::read_to_string(path).unwrap();
    assert!(!raw.contains(&raw_token));
}
