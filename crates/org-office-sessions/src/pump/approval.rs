//! Approval requests and resolutions, stall handling, and child process finalization.

use std::os::unix::process::ExitStatusExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_agent_runtime::{
    ApprovalId, ApprovalRequest, Control, Decision, Escalation, ExitInfo, Rule, RuleScope,
    RuleTool, ToolCapability, ToolName,
};
use org_proto::sessions::{ActivityPhase, PendingApprovalView, SessionState};
use org_supervise::StopMode;

use crate::credentials::{format_rfc3339_ms, now_ms, rfc3339_now};
use crate::preset::{decide_escalation_with_roots, EscalationDisposition};
use crate::redact::sanitize::sanitize_single_line_display;
use crate::redact::{redact_json, redact_text};

use super::{PumpContext, PumpLoopState, SessionRuntimeState};

/// Default time an unanswered tool approval waits before expiring (`doc-29` §7, `TASK-333.55`).
pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Applies `mutate` to this run's durable `active-turn.v1.json` record (a newer run's record is
/// never touched) and stamps `updated_at`.
pub(super) fn persist_turn_update(
    ctx: &PumpContext,
    mutate: impl FnOnce(&mut crate::recovery::ActiveTurnRecord),
) {
    let _ = ctx.store.update_active_turn(&ctx.employee_id, |persisted| {
        if persisted.run_id != ctx.run_id {
            return;
        }
        mutate(persisted);
        persisted.updated_at = rfc3339_now();
    });
}

/// Internal pending approval record pairing the redacted/sanitized display view with the
/// validated concrete [`RuleTool`] permitted for `allow_always` (computed from the raw request
/// so display sanitization can never launder a crafted tool string into an eligible `ToolName`).
#[derive(Debug, Clone)]
pub(crate) struct PendingApprovalEntry {
    pub view: PendingApprovalView,
    pub allow_always_tool: Option<RuleTool>,
    /// Redacted, bounded, single-line preview of the tool input (`TASK-333.42`). Kept off the
    /// wire session view; only the owner Inbox reads it.
    pub input_preview: Option<String>,
    /// Monotonic arrival time used to enforce the configurable approval expiry (`TASK-333.55`).
    pub requested_instant: Instant,
}

/// Longest preview of a tool's input, in characters.
pub(crate) const INPUT_PREVIEW_MAX_CHARS: usize = 500;

/// Redact again after display normalization, then bound the final preview.
pub(crate) fn safe_preview(raw: &str, active_tokens: &[&str]) -> Option<String> {
    let line = redact_text(
        &sanitize_single_line_display(&redact_text(raw, active_tokens)),
        active_tokens,
    );
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= INPUT_PREVIEW_MAX_CHARS {
        return Some(line);
    }
    let mut cut: String = line.chars().take(INPUT_PREVIEW_MAX_CHARS - 1).collect();
    cut.push('…');
    Some(cut)
}

/// Normalizes JSON strings and keys before structural redaction; private note bodies are excluded.
fn display_json(value: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(s) => Value::String(sanitize_single_line_display(s)),
        Value::Array(items) => Value::Array(items.iter().map(display_json).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    let key = sanitize_single_line_display(key);
                    let value = if key.eq_ignore_ascii_case("private_note") {
                        Value::Null
                    } else {
                        display_json(value)
                    };
                    (key, value)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Only extract an unambiguous command, following the permission policy's key selection.
pub(crate) fn input_preview(input: &serde_json::Value, active_tokens: &[&str]) -> Option<String> {
    use serde_json::Value;
    if input.is_null() || input.as_object().is_some_and(|o| o.is_empty()) {
        return None;
    }
    let mut commands = ["command", "cmd", "CommandLine"]
        .into_iter()
        .filter_map(|key| input.get(key))
        .filter(|value| !value.is_null());
    let raw = match (commands.next(), commands.next()) {
        (Some(Value::String(command)), None) => command.clone(),
        (Some(Value::Array(argv)), None) if argv.iter().all(Value::is_string) => redact_json(
            &display_json(&redact_json(&Value::Array(argv.clone()), active_tokens)),
            active_tokens,
        )
        .to_string(),
        _ => redact_json(
            &display_json(&redact_json(input, active_tokens)),
            active_tokens,
        )
        .to_string(),
    };
    safe_preview(&raw, active_tokens)
}

/// Validates whether `(escalation, tool)` may insert an `allow_always` rule (`TASK-102` P2-1):
/// requires `escalation == "none"`, a concrete valid [`ToolName`] (rejecting `"*"`, control
/// chars, whitespace, syntax chars, or oversized names), and a non-capability token (`cap:*`).
pub(crate) fn allow_always_rule_tool(escalation: &str, tool: &str) -> Option<RuleTool> {
    if escalation != "none" || is_reserved_capability_token(tool) {
        return None;
    }
    let valid = ToolName::try_from(tool).ok()?;
    RuleTool::try_from(valid.as_str()).ok()
}

/// Returns `true` when `(escalation, tool)` is eligible for `allow_always` action emission and
/// policy insertion (`TASK-102` P2-1).
pub fn is_allow_always_eligible(escalation: &str, tool: &str) -> bool {
    allow_always_rule_tool(escalation, tool).is_some()
}

fn is_reserved_capability_token(tool: &str) -> bool {
    ToolCapability::is_capability_token(tool)
        || tool
            .strip_prefix(|c: char| matches!(c, 'c' | 'C'))
            .and_then(|s| s.strip_prefix(|c: char| matches!(c, 'a' | 'A')))
            .and_then(|s| s.strip_prefix(|c: char| matches!(c, 'p' | 'P')))
            .is_some_and(|s| s.starts_with(':'))
}

fn build_pending_approval_entry(
    req: &ApprovalRequest,
    warning: &str,
    active_tokens: &[&str],
) -> PendingApprovalEntry {
    let escalation = escalation_label(req.effective_escalation());
    let safe_tool = sanitize_single_line_display(&redact_text(&req.tool, active_tokens));
    let safe_reason = sanitize_single_line_display(&redact_text(warning, active_tokens));
    let allow_always_tool = (safe_tool == req.tool)
        .then(|| allow_always_rule_tool(escalation, &req.tool))
        .flatten();
    PendingApprovalEntry {
        view: PendingApprovalView {
            approval_id: req.id.as_str().to_owned(),
            tool: safe_tool,
            escalation: escalation.to_owned(),
            reason: (!safe_reason.is_empty()).then_some(safe_reason),
            requested_at: format_rfc3339_ms(now_ms()),
        },
        allow_always_tool,
        input_preview: (!req.tool.eq_ignore_ascii_case("ExitPlanMode"))
            .then(|| input_preview(&req.input, active_tokens))
            .flatten(),
        requested_instant: Instant::now(),
    }
}

pub(super) fn handle_approval_request(
    state: &mut SessionRuntimeState,
    req: &ApprovalRequest,
    active_tokens: &[&str],
) -> (Option<Control>, Option<String>) {
    let writable_roots = state
        .sandbox_enabled
        .then_some(state.writable_roots.as_slice());
    match decide_escalation_with_roots(
        req,
        &state.policy,
        state.preset,
        state.allowed_tools.as_deref(),
        writable_roots,
    ) {
        EscalationDisposition::AllowByPolicy => (
            Some(Control::Answer {
                request_id: req.id.clone(),
                decision: Decision::AllowOnce,
            }),
            None,
        ),
        EscalationDisposition::AutoDeny { reason } => {
            let redacted = redact_text(&reason, active_tokens);
            (
                Some(Control::Answer {
                    request_id: req.id.clone(),
                    decision: Decision::Deny {
                        message: Some(redacted.clone()),
                        stop_turn: false,
                    },
                }),
                Some(redacted),
            )
        }
        EscalationDisposition::EscalateToOwner { warning } => {
            state.state = SessionState::WaitingApproval;
            let entry = build_pending_approval_entry(req, &warning, active_tokens);
            if let Some(existing) = state
                .pending_approvals
                .iter_mut()
                .find(|p| p.view.approval_id == entry.view.approval_id)
            {
                let original_instant = existing.requested_instant;
                let original_requested_at = existing.view.requested_at.clone();
                *existing = entry;
                existing.requested_instant = original_instant;
                existing.view.requested_at = original_requested_at;
            } else {
                state.pending_approvals.push(entry);
            }
            (None, None)
        }
    }
}

pub(super) fn escalation_label(e: Escalation) -> &'static str {
    match e {
        Escalation::None => "none",
        Escalation::SandboxBypass => "sandbox_bypass",
        Escalation::PermissionChange => "permission_change",
        _ => "unknown",
    }
}

pub(super) fn notify_approval_changed(ctx: &PumpContext) {
    if let Some(hook) = ctx.hooks.on_approval_changed.as_ref() {
        hook();
    }
}

pub(super) fn notify_recovery_required(ctx: &PumpContext, reason: Option<&str>) {
    if let Some(hook) = ctx.hooks.on_recovery_required.as_ref() {
        hook(&ctx.employee_id, reason);
    }
}

pub(super) fn begin_pump_teardown(ctx: &PumpContext) {
    let had_approvals = {
        let mut guard = ctx.state.lock().unwrap_or_else(|p| p.into_inner());
        let had = !guard.pending_approvals.is_empty();
        guard.pending_approvals.clear();
        // Turns still queued die with the pump (a preserved failover carries its own objective).
        guard.queued_turns = 0;
        guard.serving_task = None;
        if !matches!(
            guard.state,
            SessionState::StallLocked | SessionState::RecoveryRequired
        ) {
            guard.state = SessionState::Stopping;
        }
        had
    };
    if had_approvals {
        notify_approval_changed(ctx);
    }
}

/// Removes `approval_id` from `guard.pending_approvals` and appends an `allow_always` policy rule
/// when eligible. Returns `true` if a matching pending approval was removed.
pub(crate) fn remove_pending_approval_locked(
    guard: &mut SessionRuntimeState,
    approval_id: &str,
    allow_always_tool: Option<&str>,
) -> bool {
    let matched_rule_tool = guard
        .pending_approvals
        .iter()
        .find(|p| p.view.approval_id == approval_id)
        .and_then(|p| {
            let requested = allow_always_tool?;
            let stored = p.allow_always_tool.as_ref()?;
            if stored.as_str() != requested {
                return None;
            }
            allow_always_rule_tool(&p.view.escalation, requested)
        });
    let before = guard.pending_approvals.len();
    guard
        .pending_approvals
        .retain(|p| p.view.approval_id != approval_id);
    if let Some(tool) = matched_rule_tool {
        guard.policy.allow.push(Rule {
            tool,
            scope: RuleScope::Any,
        });
        guard.policy.version = guard.policy.version.saturating_add(1);
    }
    guard.pending_approvals.len() < before
}

pub(super) fn apply_approval_resolution(
    state: &Arc<Mutex<SessionRuntimeState>>,
    approval_id: &str,
    allow_always_tool: Option<&str>,
) -> bool {
    let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
    let removed = remove_pending_approval_locked(&mut guard, approval_id, allow_always_tool);
    if guard.pending_approvals.is_empty() && guard.state == SessionState::WaitingApproval {
        guard.state = SessionState::Running;
    }
    removed
}

fn format_timeout_label(timeout: Duration) -> String {
    let secs = timeout.as_secs();
    if secs >= 60 && secs.is_multiple_of(60) {
        let mins = secs / 60;
        if mins == 1 {
            "1 minute".to_owned()
        } else {
            format!("{mins} minutes")
        }
    } else if secs >= 1 {
        format!("{secs}s")
    } else {
        format!("{}ms", timeout.as_millis())
    }
}

/// Denial text delivered to the agent when an unanswered approval expires (`doc-29` §7,
/// `TASK-333.55` AC #1 & #3): instructs the agent to block its task with the command and reason
/// and notify the person it works for / owner if required, or continue without needing approval.
pub(crate) fn approval_expired_denial_message(
    tool: &str,
    input_preview: Option<&str>,
    timeout: Duration,
) -> String {
    let wait = format_timeout_label(timeout);
    let subject = match input_preview {
        Some(cmd) if !cmd.is_empty() => format!("{tool} (`{cmd}`)"),
        _ => tool.to_owned(),
    };
    format!(
        "Approval for {subject} expired after {wait} without a response and was denied. \
         If this command is really needed, set your task to blocked (waiting on the owner) \
         with the exact command and why it is needed, and notify the person you work for \
         and the owner (via DM or the task thread). Otherwise, continue with an approach \
         that needs no approval."
    )
}

/// Expires any pending tool approval that has exceeded [`PumpContext::approval_timeout`],
/// records an `approval_expired` history entry, notifies approval observers, and returns the
/// `Control::Answer(Decision::Deny { stop_turn: false })` frames for the pump loop to deliver
/// to the runtime (`doc-29` §7, `TASK-333.55`).
pub(super) fn drain_expired_approvals(
    ctx: &PumpContext,
    loop_state: &mut PumpLoopState,
    now: Instant,
) -> Vec<Control> {
    let expired: Vec<PendingApprovalEntry> = {
        let mut state = ctx.state.lock().unwrap_or_else(|p| p.into_inner());
        let has_expired = state
            .pending_approvals
            .iter()
            .any(|p| now.saturating_duration_since(p.requested_instant) >= ctx.approval_timeout);
        if !has_expired {
            return Vec::new();
        }
        let mut expired = Vec::new();
        let mut remaining = Vec::with_capacity(state.pending_approvals.len());
        for entry in state.pending_approvals.drain(..) {
            if now.saturating_duration_since(entry.requested_instant) >= ctx.approval_timeout {
                expired.push(entry);
            } else {
                remaining.push(entry);
            }
        }
        state.pending_approvals = remaining;
        if state.pending_approvals.is_empty() && state.state == SessionState::WaitingApproval {
            state.state = SessionState::Running;
            state.watchdog.record_activity(now);
            loop_state.mid_turn_dirty = true;
        }
        expired
    };
    notify_approval_changed(ctx);
    ctx.with_active_secrets(|token_refs| {
        let mut controls = Vec::with_capacity(expired.len());
        for entry in expired {
            let denial = redact_text(
                &approval_expired_denial_message(
                    &entry.view.tool,
                    entry.input_preview.as_deref(),
                    ctx.approval_timeout,
                ),
                token_refs,
            );
            let timeout_ms = u64::try_from(ctx.approval_timeout.as_millis()).unwrap_or(u64::MAX);
            let note = serde_json::json!({
                "type": "approval_expired",
                "run_id": ctx.run_id,
                "approval_id": entry.view.approval_id,
                "tool": entry.view.tool,
                "reason": "approval_expired",
                "timeout_ms": timeout_ms,
                "at": rfc3339_now(),
            });
            let _ = ctx
                .store
                .append_history(&ctx.employee_id, &note, token_refs);
            controls.push(Control::Answer {
                request_id: ApprovalId::new(entry.view.approval_id),
                decision: Decision::Deny {
                    message: Some(denial),
                    stop_turn: false,
                },
            });
        }
        controls
    })
}

fn emit_stall_warning(
    ctx: &PumpContext,
    runtime_id: Option<String>,
    since: Option<String>,
    silent_for: std::time::Duration,
) {
    let note = serde_json::json!({
        "type": "turn_stall_suspected",
        "run_id": ctx.run_id,
        "runtime_id": runtime_id,
        "silent_ms": silent_for.as_millis() as u64,
        "since": since,
        "at": rfc3339_now(),
    });
    let _ = ctx.store.append_history(&ctx.employee_id, &note, &[]);
    org_observability::emit(
        org_observability::Event::TurnStallSuspected,
        &ctx.employee_id,
        Some(&ctx.run_id),
        "no_runtime_events",
    );
    eprintln!(
        "org-office-sessions: warning: turn for {} has had no runtime progress events for {}s (run={})",
        ctx.employee_id,
        silent_for.as_secs(),
        ctx.run_id
    );
}

struct StallRecord {
    runtime_id: Option<String>,
    silent_ms: u64,
    stalls: u32,
    locked: bool,
    reason: String,
    activity_phase: Option<ActivityPhase>,
    active_tool: Option<String>,
    running_subagents: Vec<String>,
}

fn emit_turn_stalled(ctx: &PumpContext, rec: &StallRecord) {
    let note = serde_json::json!({
        "type": "turn_stalled",
        "run_id": ctx.run_id,
        "runtime_id": rec.runtime_id,
        "reason": rec.reason,
        "silent_ms": rec.silent_ms,
        "consecutive_stalls": rec.stalls,
        "stall_locked": rec.locked,
        "activity_phase": rec.activity_phase,
        "active_tool": rec.active_tool,
        "running_subagents": rec.running_subagents,
        "at": rfc3339_now(),
    });
    ctx.with_active_secrets(|token_refs| {
        let _ = ctx
            .store
            .append_history(&ctx.employee_id, &note, token_refs);
    });
    org_observability::emit(
        org_observability::Event::TurnStalled,
        &ctx.employee_id,
        Some(&ctx.run_id),
        if rec.locked {
            "stall_locked"
        } else {
            "watchdog_reaped"
        },
    );
}

pub(super) fn check_and_handle_stall(ctx: &PumpContext, now: Instant) -> bool {
    let mut state = ctx.state.lock().unwrap_or_else(|p| p.into_inner());
    if !state.pending_approvals.is_empty() {
        // Time spent waiting for an approval is bounded by `approval_timeout`, not the stall
        // watchdog: keep the stall timer fresh until approvals resolve or expire.
        state.watchdog.record_activity(now);
        return false;
    }
    if !state.watchdog.is_stalled(now) {
        if let Some(silent_for) = state.watchdog.check_stall_warning(now) {
            let runtime_id = state.runtime_id.clone();
            let since = state.watchdog.stall_warning_since().map(str::to_owned);
            drop(state);
            emit_stall_warning(ctx, runtime_id, since, silent_for);
        }
        return false;
    }
    let silent_ms = u64::try_from(state.watchdog.silent_for(now).as_millis()).unwrap_or(u64::MAX);
    let runtime_id = state.runtime_id.clone();
    let activity_phase = state.activity.phase;
    let active_tool = state.activity.active_tool_name.clone();
    let running_subagents = state.backgrounds.running_labels();
    let locked = state.watchdog.record_stall(now);
    let _ = state.backgrounds.reap_all(rfc3339_now());
    state.state = if locked {
        SessionState::StallLocked
    } else {
        SessionState::Stopped
    };
    let reason = match active_tool.as_deref() {
        Some(tool) => format!(
            "turn stalled after {silent_ms}ms while running {tool} and was reaped by watchdog"
        ),
        None => {
            format!("turn stalled after {silent_ms}ms with no progress and was reaped by watchdog")
        }
    };
    state.last_error = Some(reason.clone());
    let stalls = state.watchdog.consecutive_stalls();
    drop(state);
    emit_turn_stalled(
        ctx,
        &StallRecord {
            runtime_id,
            silent_ms,
            stalls,
            locked,
            reason,
            activity_phase,
            active_tool,
            running_subagents,
        },
    );
    persist_turn_update(ctx, |rec| {
        rec.active = false;
        rec.consecutive_stalls = stalls;
        rec.stall_locked = locked;
        rec.wakes.clear();
    });
    true
}

pub(super) fn record_stop_note(ctx: &PumpContext, reason: &str) {
    let mut state = ctx.state.lock().unwrap_or_else(|p| p.into_inner());
    state.state = SessionState::Stopping;
    let _ = state.backgrounds.reap_all(rfc3339_now());
    let note = serde_json::json!({
        "type": "office_stop",
        "reason": reason,
        "at": rfc3339_now(),
    });
    let _ = ctx.store.append_history(&ctx.employee_id, &note, &[]);
}

pub(crate) fn finalize_child(
    mut child: org_supervise::OwnedChild,
    stdin: org_supervise::ChildStdin,
    session: &mut Box<dyn org_agent_runtime::Session>,
    ctx: &PumpContext,
    mode: StopMode,
    suspended: bool,
) -> bool {
    let accepted = ctx
        .bindings
        .accepted_commands(&ctx.employee_id)
        .into_iter()
        .map(|c| c.summary)
        .collect::<Vec<_>>();
    ctx.bindings.revoke(&ctx.employee_id, Some(&ctx.run_id));
    let _ = std::fs::remove_file(&ctx.binding_file);
    if let Ok(policy) = org_supervise::runtime::stop_policy(&ctx.stop_plan) {
        let _ = child.stop(&stdin, &policy, mode);
    } else {
        let _ = stdin.close();
    }
    let sockets = org_supervise::runtime::socket_cleanup(&ctx.cleanup_paths).unwrap_or_default();
    let (cleanup_verified, exit_info) = match child.cleanup_and_reap(&sockets) {
        Ok(report) => (
            true,
            ExitInfo {
                code: report.status.code(),
                signal: report.status.signal(),
            },
        ),
        Err(_) => (
            false,
            ExitInfo {
                code: None,
                signal: None,
            },
        ),
    };
    if let Some(cleanup) = &ctx.materialized_credential_cleanup {
        let _ = cleanup.remove();
    }
    let _ = session.on_exit(exit_info, Instant::now());
    // Purge every leftover turn-scoped staged attachment directory on child exit/crash/stop (`TASK-98.3` AC #3).
    crate::turn_attachments::purge_all_stale_turn_dirs(&ctx.attachments_root);
    const CLEANUP_UNVERIFIED_REASON: &str = "child process cleanup could not be verified";
    settle_finalized_state(ctx, cleanup_verified, suspended);
    let mut freshly_entered = false;
    persist_turn_update(ctx, |rec| {
        rec.active = false;
        if !cleanup_verified {
            freshly_entered = !rec.recovery_required;
            rec.recovery_required = true;
            if rec.recovery_reason.is_none() {
                rec.recovery_reason = Some(CLEANUP_UNVERIFIED_REASON.to_owned());
            }
        }
        if rec.accepted_commands.len() < accepted.len() {
            rec.accepted_commands = accepted;
        }
    });
    if freshly_entered {
        notify_recovery_required(ctx, Some(CLEANUP_UNVERIFIED_REASON));
    }
    cleanup_verified
}

fn settle_finalized_state(ctx: &PumpContext, cleanup_verified: bool, suspended: bool) {
    let had_approvals = {
        let mut state = ctx.state.lock().unwrap_or_else(|p| p.into_inner());
        let had = !state.pending_approvals.is_empty();
        state.pending_approvals.clear();
        state.watchdog.clear_stall_warning();
        let _ = state.backgrounds.reap_all(rfc3339_now());
        if !cleanup_verified {
            state.state = SessionState::RecoveryRequired;
            state.recovery_required = true;
            state.last_error = Some("child process cleanup could not be verified".into());
        } else if suspended {
            state.state = SessionState::Suspended;
        } else if !matches!(
            state.state,
            SessionState::StallLocked | SessionState::RecoveryRequired
        ) {
            state.state = SessionState::Stopped;
        }
        had
    };
    if had_approvals {
        notify_approval_changed(ctx);
    }
}
