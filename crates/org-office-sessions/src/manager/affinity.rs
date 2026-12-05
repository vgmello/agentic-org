//! Two-stage warm/fresh session affinity guard (`TASK-92.1`, ADR-0028).
//!
//! Validates `MemberSessionStartParams::{fresh, resume_runtime_session_id}` and decides whether
//! a requested `runtime_session_id` may be resumed safely or must fall back to a clean fresh
//! session with an explicit notice (guarding runtimes where `resume_ignores_cwd` is true or
//! `resume_applies_instructions` is false, such as Claude Code).

use org_agent_runtime::carryover::ProjectionMode;
use org_agent_runtime::{Capabilities, NativeResumeScope};
use org_office::organization_family::records::ProviderAuthMode;
use org_proto::sessions::{MemberSessionStartParams, SessionState};
use org_proto::{ApiError, ErrorCode};

use crate::binding::RunBindingRegistry;
use crate::credentials::rfc3339_now;
use crate::partition::PartitionKey;
use crate::recovery::{SessionAffinityEntry, SessionStore};
use crate::transcript::is_safe_session_id;

/// Strips the trailing `:conn=<id>` suffix from a launch `spec_hash` so same-harness API-key swaps
/// can verify identical instructions, tools, permissions, mounts, and MCP directories without
/// falsely triggering projection rewrite (`TASK-433.2`).
pub(super) fn spec_hash_without_conn(hash: &str) -> &str {
    hash.split(":conn=").next().unwrap_or(hash)
}

/// How a session launch continues prior conversation state (`TASK-433.2`, ADR-0048).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransitionStrategy {
    /// Continue via the runtime's native resume session ID.
    NativeResume,
    /// Open a fresh session and inject a deterministic signed `ContextProjectionPacket` v1.
    ProjectContext(ProjectionMode),
}

/// Source session metadata carried across a failover or resume-failure relaunch (`TASK-433.2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TransitionSource {
    pub runtime_id: String,
    pub runtime_session_id: Option<String>,
    pub connection_id: Option<String>,
    pub auth_mode: Option<ProviderAuthMode>,
    pub reason: &'static str,
}

/// Automatic context projection staged for a fresh launch when native resume cannot safely cross
/// harnesses, subscriptions, or a refused native resume (`TASK-433.2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AutoProjectionRequest {
    pub source_session_id: Option<String>,
    pub mode: ProjectionMode,
}

/// Launch parameters needed to decide native resume vs automatic context projection (`TASK-433.2`).
pub(super) struct LaunchResumeInput<'a> {
    pub(super) connection_id: Option<&'a str>,
    pub(super) auth_mode: Option<ProviderAuthMode>,
    pub(super) workspace_spec_str: &'a str,
    pub(super) spec_hash: &'a str,
    pub(super) resume_runtime_session_id: Option<&'a str>,
    pub(super) force_fresh: bool,
    pub(super) enforce_affinity_guard: bool,
    pub(super) allow_sandbox_spec_change: bool,
    pub(super) is_failover_switch: bool,
    pub(super) failover_source: Option<&'a TransitionSource>,
    pub(super) partition: Option<&'a PartitionKey>,
}

/// Outcome of deciding resume vs automatic context projection at session launch (`TASK-433.2`).
pub(super) struct LaunchResumePlan {
    pub(super) effective_resume: Option<String>,
    pub(super) fallback_notice: Option<String>,
    pub(super) auto_projection: Option<AutoProjectionRequest>,
}

/// Decides whether a transition from `(source_runtime_id, source_connection_id, source_auth_mode)`
/// to `(target_runtime_id, target_connection_id, target_auth_mode)` may safely use native resume
/// or must project context deterministically (`TASK-433.2`, ADR-0048).
pub(crate) fn decide_transition_migration(
    source_runtime_id: &str,
    source_connection_id: Option<&str>,
    source_auth_mode: Option<ProviderAuthMode>,
    target_runtime_id: &str,
    target_connection_id: Option<&str>,
    target_auth_mode: Option<ProviderAuthMode>,
    target_scope: NativeResumeScope,
) -> TransitionStrategy {
    if source_runtime_id != target_runtime_id {
        return TransitionStrategy::ProjectContext(ProjectionMode::CrossHarnessSwitch);
    }
    if source_connection_id == target_connection_id {
        return TransitionStrategy::NativeResume;
    }
    if target_scope == NativeResumeScope::SameHarnessApiKey
        && source_auth_mode == Some(ProviderAuthMode::ApiKey)
        && target_auth_mode == Some(ProviderAuthMode::ApiKey)
    {
        return TransitionStrategy::NativeResume;
    }
    TransitionStrategy::ProjectContext(ProjectionMode::SubscriptionFailover)
}

/// How a session start treats an already-live warm handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum WarmReuseControl<'a> {
    /// Normal behavior: reuse an idle/running handle when workspace & route still match.
    #[default]
    Default,
    /// Force a brand-new clean session (`fresh = true`).
    ForceFresh,
    /// Recycle an idle handle into a fresh session, but queue onto a busy one: a pending
    /// carry-over opens the next fresh session without refusing a person's turn (`TASK-391.1`).
    FreshWhenIdle,
    /// Target an explicit prior runtime session ID; recycle an idle handle so launch runs
    /// the `(same_runtime && same_workspace && same_spec_hash)` guard.
    RequireSession(&'a str),
}

/// Decides whether `control` forces recycling an idle warm handle or refuses a busy one.
pub(super) fn control_stop_reason(
    control: WarmReuseControl<'_>,
    state: SessionState,
) -> Result<Option<&'static str>, ApiError> {
    match control {
        WarmReuseControl::Default => Ok(None),
        WarmReuseControl::ForceFresh => {
            if state != SessionState::Idle {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "cannot start a fresh session while agent is busy",
                ));
            }
            Ok(Some("fresh_session_requested"))
        }
        WarmReuseControl::FreshWhenIdle => {
            Ok((state == SessionState::Idle).then_some("carryover_pending"))
        }
        WarmReuseControl::RequireSession(_) => {
            if state != SessionState::Idle {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "cannot switch runtime session while agent is busy",
                ));
            }
            Ok(Some("session_switch_requested"))
        }
    }
}

/// Runs [`resolve_safe_resume`] and appends a `resume_fallback_fresh` history event on fallback.
pub(super) fn resolve_and_audit_resume(
    store: &SessionStore,
    bindings: &RunBindingRegistry,
    check: &ResumeAffinityCheck<'_>,
) -> ResumeResolution {
    let res = resolve_safe_resume(store, check);
    if let Some(reason) = res.fallback_reason {
        let tokens = bindings.active_tokens();
        let refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
        let _ = store.append_history(
            check.employee_id,
            &serde_json::json!({
                "type": "resume_fallback_fresh",
                "requested_runtime_session_id": check.requested_resume,
                "reason": reason,
                "at": rfc3339_now(),
            }),
            &refs,
        );
    }
    res
}

/// Inputs to the safe-resume affinity check.
pub(super) struct ResumeAffinityCheck<'a> {
    pub(super) employee_id: &'a str,
    pub(super) requested_resume: Option<&'a str>,
    pub(super) force_fresh: bool,
    pub(super) enforce_affinity_guard: bool,
    /// `true` strictly for a `WakeKind::SandboxRefresh` continuation recycle (`TASK-160`), where
    /// mid-turn `worktree.prepare` deliberately updated sandbox writable roots / settings without
    /// changing runtime or workspace.
    pub(super) allow_sandbox_spec_change: bool,
    pub(super) runtime_id: &'a str,
    pub(super) connection_id: Option<&'a str>,
    pub(super) auth_mode: Option<ProviderAuthMode>,
    pub(super) workspace: &'a str,
    pub(super) spec_hash: &'a str,
    pub(super) capabilities: Capabilities,
}

/// Outcome of deciding whether to pass `resume` to the runtime or fall back to fresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResumeResolution {
    pub(super) effective_resume: Option<String>,
    pub(super) fallback_notice: Option<String>,
    pub(super) fallback_reason: Option<&'static str>,
    pub(super) auto_projection_mode: Option<ProjectionMode>,
}

/// Validates `fresh` and `resume_runtime_session_id` on `MemberSessionStartParams`.
pub(super) fn validate_start_affinity_params(
    params: &MemberSessionStartParams,
) -> Result<WarmReuseControl<'_>, ApiError> {
    if params.fresh && params.resume_runtime_session_id.is_some() {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "fresh cannot be combined with resume_runtime_session_id",
        ));
    }
    if let Some(raw) = params.resume_runtime_session_id.as_deref() {
        if raw.trim().is_empty() || !is_safe_session_id(raw) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid resume_runtime_session_id",
            ));
        }
        return Ok(WarmReuseControl::RequireSession(raw));
    }
    if params.fresh {
        return Ok(WarmReuseControl::ForceFresh);
    }
    Ok(WarmReuseControl::Default)
}

/// Resolves whether `check.requested_resume` may safely be resumed under `(same_runtime &&
/// same_workspace && same_spec_hash)`.
pub(super) fn resolve_safe_resume(
    store: &SessionStore,
    check: &ResumeAffinityCheck<'_>,
) -> ResumeResolution {
    if check.force_fresh {
        return ResumeResolution {
            effective_resume: None,
            fallback_notice: None,
            fallback_reason: None,
            auto_projection_mode: None,
        };
    }
    let Some(requested) = check
        .requested_resume
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return ResumeResolution {
            effective_resume: None,
            fallback_notice: None,
            fallback_reason: None,
            auto_projection_mode: None,
        };
    };
    let recorded = store
        .lookup_session_affinity(check.employee_id, requested)
        .ok()
        .flatten();
    let needs_strict_guard = check.enforce_affinity_guard || check.capabilities.resume_ignores_cwd;
    match recorded {
        Some(entry) => evaluate_recorded_entry(requested, &entry, check),
        None if needs_strict_guard => fallback(
            requested,
            "unverified_session_affinity",
            "no recorded workspace/instruction snapshot matched that session",
            None,
        ),
        None => ResumeResolution {
            effective_resume: Some(requested.to_owned()),
            fallback_notice: None,
            fallback_reason: None,
            auto_projection_mode: None,
        },
    }
}

fn evaluate_recorded_entry(
    requested: &str,
    entry: &SessionAffinityEntry,
    check: &ResumeAffinityCheck<'_>,
) -> ResumeResolution {
    let strategy = decide_transition_migration(
        &entry.runtime_id,
        entry.connection_id.as_deref(),
        entry.auth_mode,
        check.runtime_id,
        check.connection_id,
        check.auth_mode,
        check.capabilities.native_resume_scope,
    );
    let same_runtime = entry.runtime_id == check.runtime_id;
    let same_workspace = entry.workspace == check.workspace;
    let same_spec_hash = if strategy == TransitionStrategy::NativeResume {
        spec_hash_without_conn(&entry.spec_hash) == spec_hash_without_conn(check.spec_hash)
    } else {
        false
    };
    if strategy == TransitionStrategy::NativeResume && same_workspace && same_spec_hash {
        return ResumeResolution {
            effective_resume: Some(requested.to_owned()),
            fallback_notice: None,
            fallback_reason: None,
            auto_projection_mode: None,
        };
    }
    if let TransitionStrategy::ProjectContext(mode) = strategy {
        let (reason, detail) = if !same_runtime {
            (
                "runtime_changed",
                "the agent's active runtime changed since that session ran",
            )
        } else {
            (
                "subscription_or_connection_changed",
                "the agent's provider connection changed and cannot safely share native resume state",
            )
        };
        let auto_mode = (same_workspace && !check.enforce_affinity_guard).then_some(mode);
        return fallback(requested, reason, detail, auto_mode);
    }
    let strict_mismatch = check.enforce_affinity_guard
        || !same_runtime
        || (!same_workspace && check.capabilities.resume_ignores_cwd)
        || (!same_spec_hash
            && !check.capabilities.resume_applies_instructions
            && !check.allow_sandbox_spec_change);
    if !strict_mismatch {
        return ResumeResolution {
            effective_resume: Some(requested.to_owned()),
            fallback_notice: None,
            fallback_reason: None,
            auto_projection_mode: None,
        };
    }
    let (reason, detail) = if !same_workspace {
        (
            "workspace_changed",
            "the session workspace changed since that session ran",
        )
    } else {
        (
            "instructions_or_spec_changed",
            "the agent's instructions or execution spec changed since that session ran",
        )
    };
    fallback(requested, reason, detail, None)
}

fn fallback(
    requested: &str,
    reason: &'static str,
    detail: &str,
    auto_projection_mode: Option<ProjectionMode>,
) -> ResumeResolution {
    ResumeResolution {
        effective_resume: None,
        fallback_notice: Some(format!(
            "[Session notice: started a fresh session instead of resuming `{requested}` because {detail}. Re-inspect the full target context before concluding.]"
        )),
        fallback_reason: Some(reason),
        auto_projection_mode,
    }
}

/// Prepends `notice` to `objective` when a warm resume fell back to a fresh session.
pub(super) fn prepend_fallback_notice(notice: Option<&str>, objective: String) -> String {
    let Some(notice) = notice else {
        return objective;
    };
    if objective.is_empty() {
        notice.to_owned()
    } else {
        format!("{notice}\n\n{objective}")
    }
}

/// Builds a `session_affinity` entry for the current timestamp.
pub(super) fn affinity_entry(
    runtime_session_id: impl Into<String>,
    runtime_id: impl Into<String>,
    connection_id: Option<String>,
    auth_mode: Option<ProviderAuthMode>,
    workspace: impl Into<String>,
    spec_hash: impl Into<String>,
) -> SessionAffinityEntry {
    SessionAffinityEntry {
        runtime_session_id: runtime_session_id.into(),
        runtime_id: runtime_id.into(),
        connection_id,
        auth_mode,
        workspace: workspace.into(),
        spec_hash: spec_hash.into(),
        recorded_at: rfc3339_now(),
    }
}

pub(super) fn next_uuid_v4() -> Result<String, ApiError> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut b = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| ApiError::new(ErrorCode::Unavailable, "system entropy unavailable"))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    ))
}

pub(super) fn ensure_warm_sandbox_not_stale(sandbox_topology_stale: bool) -> Result<(), ApiError> {
    if sandbox_topology_stale {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "sandboxed session topology is stale while busy; wait for current turn to finish or stop session first",
        ));
    }
    Ok(())
}

pub(super) fn is_warm_state_reusable(state: SessionState) -> bool {
    !matches!(
        state,
        SessionState::Stopped
            | SessionState::Stopping
            | SessionState::Suspended
            | SessionState::StallLocked
            | SessionState::RecoveryRequired
    )
}

fn affinity_workspace_matches(
    store: &SessionStore,
    emp_id: &str,
    runtime_session_id: &str,
    workspace_spec_str: &str,
) -> bool {
    match store
        .lookup_session_affinity(emp_id, runtime_session_id)
        .ok()
        .flatten()
    {
        Some(entry) => entry.workspace == workspace_spec_str,
        None => true,
    }
}

impl super::SessionManager {
    pub(super) fn resolve_effective_resume_for_launch(
        &self,
        emp_id: &str,
        adapter: &dyn org_agent_runtime::AgentRuntime,
        input: &LaunchResumeInput<'_>,
    ) -> LaunchResumePlan {
        let runtime_id = adapter.id().as_str().to_owned();
        let capabilities = adapter.capabilities();
        let resume_res = resolve_and_audit_resume(
            &self.store,
            &self.bindings,
            &ResumeAffinityCheck {
                employee_id: emp_id,
                requested_resume: input.resume_runtime_session_id,
                force_fresh: input.force_fresh,
                enforce_affinity_guard: input.enforce_affinity_guard,
                allow_sandbox_spec_change: input.allow_sandbox_spec_change,
                runtime_id: &runtime_id,
                connection_id: input.connection_id,
                auth_mode: input.auth_mode,
                workspace: input.workspace_spec_str,
                spec_hash: input.spec_hash,
                capabilities: capabilities.clone(),
            },
        );
        // A cold start always consumes its partition's saved conversation, so a stale one can
        // never outlive a fresh start; a failover switch leaves it for the next start.
        let saved = (!input.is_failover_switch)
            .then(|| {
                let partition = input.partition.map_or("", PartitionKey::as_str);
                self.store
                    .take_resumable_session(emp_id, partition)
                    .ok()
                    .flatten()
            })
            .flatten();

        if let Some(explicit) = resume_res.effective_resume {
            return LaunchResumePlan {
                effective_resume: Some(explicit),
                fallback_notice: resume_res.fallback_notice,
                auto_projection: None,
            };
        }
        if input.force_fresh {
            return LaunchResumePlan {
                effective_resume: None,
                fallback_notice: resume_res.fallback_notice,
                auto_projection: None,
            };
        }
        if resume_res.fallback_notice.is_some() || input.resume_runtime_session_id.is_some() {
            let auto_projection = resume_res.auto_projection_mode.and_then(|mode| {
                input
                    .resume_runtime_session_id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|rsid| AutoProjectionRequest {
                        source_session_id: Some(rsid.to_owned()),
                        mode,
                    })
            });
            return LaunchResumePlan {
                effective_resume: None,
                fallback_notice: resume_res.fallback_notice,
                auto_projection,
            };
        }
        if let Some(src) = input.failover_source {
            if src.reason == "resume_failed" {
                let auto_projection = src
                    .runtime_session_id
                    .as_ref()
                    .filter(|rsid| {
                        affinity_workspace_matches(
                            &self.store,
                            emp_id,
                            rsid,
                            input.workspace_spec_str,
                        )
                    })
                    .map(|rsid| AutoProjectionRequest {
                        source_session_id: Some(rsid.clone()),
                        mode: ProjectionMode::ResumeFallback,
                    });
                return LaunchResumePlan {
                    effective_resume: None,
                    fallback_notice: None,
                    auto_projection,
                };
            }
            let strategy = decide_transition_migration(
                &src.runtime_id,
                src.connection_id.as_deref(),
                src.auth_mode,
                &runtime_id,
                input.connection_id,
                input.auth_mode,
                capabilities.native_resume_scope,
            );
            return match strategy {
                TransitionStrategy::NativeResume => {
                    let effective_resume = src.runtime_session_id.as_deref().and_then(|rsid| {
                        let entry = self.store.lookup_session_affinity(emp_id, rsid).ok()??;
                        let matches = entry.runtime_id == runtime_id
                            && entry.workspace == input.workspace_spec_str
                            && spec_hash_without_conn(&entry.spec_hash)
                                == spec_hash_without_conn(input.spec_hash);
                        matches.then(|| rsid.to_owned())
                    });
                    LaunchResumePlan {
                        effective_resume,
                        fallback_notice: None,
                        auto_projection: None,
                    }
                }
                TransitionStrategy::ProjectContext(mode) => {
                    let auto_projection = src
                        .runtime_session_id
                        .as_ref()
                        .filter(|rsid| {
                            affinity_workspace_matches(
                                &self.store,
                                emp_id,
                                rsid,
                                input.workspace_spec_str,
                            )
                        })
                        .map(|rsid| AutoProjectionRequest {
                            source_session_id: Some(rsid.clone()),
                            mode,
                        });
                    LaunchResumePlan {
                        effective_resume: None,
                        fallback_notice: None,
                        auto_projection,
                    }
                }
            };
        }
        let Some(saved) = saved else {
            return LaunchResumePlan {
                effective_resume: None,
                fallback_notice: None,
                auto_projection: None,
            };
        };
        if saved.workspace != input.workspace_spec_str {
            return LaunchResumePlan {
                effective_resume: None,
                fallback_notice: None,
                auto_projection: None,
            };
        }
        let strategy = decide_transition_migration(
            &saved.runtime_id,
            saved.connection_id.as_deref(),
            saved.auth_mode,
            &runtime_id,
            input.connection_id,
            input.auth_mode,
            capabilities.native_resume_scope,
        );
        match strategy {
            TransitionStrategy::NativeResume => {
                // Only the exact same runtime, workspace, and own launch spec (instructions,
                // tools, permissions, mounts; excluding model/effort and `:conn=` for eligible
                // `SameHarnessApiKey` swaps) resumes natively (`TASK-333.75`, `TASK-433.2`).
                let effective_resume = (spec_hash_without_conn(&saved.spec_hash)
                    == spec_hash_without_conn(input.spec_hash))
                .then_some(saved.runtime_session_id);
                LaunchResumePlan {
                    effective_resume,
                    fallback_notice: None,
                    auto_projection: None,
                }
            }
            TransitionStrategy::ProjectContext(mode) => LaunchResumePlan {
                effective_resume: None,
                fallback_notice: None,
                auto_projection: Some(AutoProjectionRequest {
                    source_session_id: Some(saved.runtime_session_id),
                    mode,
                }),
            },
        }
    }
}
