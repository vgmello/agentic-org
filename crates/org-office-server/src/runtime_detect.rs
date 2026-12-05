//! Office-host CLI runtime detection for `provider.cli_runtimes.list` (`TASK-418`).
//!
//! Probes the canonical Top-6 CLIs ([`org_proto::runtimes::KNOWN_CLI_RUNTIMES`]) without spawning
//! external processes, consulting the office's [`RuntimeRegistry`] first when populated (so
//! explicit `binary_overrides` are honored and fail closed) and falling back to safe executable
//! discovery across `PATH` and standard user-local / Homebrew bin directories.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use org_office::{Office, OfficeRole};
use org_office_sessions::RuntimeRegistry;
use org_proto::org::{AgentStatus, MemberKind};
use org_proto::runtimes::{DetectedCliRuntime, KNOWN_CLI_RUNTIMES};
use org_proto::{ApiError, ErrorCode};

/// Enforces caller authorization for office-local provider discovery reads (matches
/// `provider.connection.list` and `provider.binding.list`: active org member, or the local
/// satellite operator principal on a satellite office).
pub(crate) fn require_active_caller(office: &Office, caller: &str) -> Result<(), ApiError> {
    let info = office.info();
    if info.role == OfficeRole::Satellite && caller == info.office_id {
        return Ok(());
    }
    let snapshot = office
        .org_snapshot()
        .map_err(|e| ApiError::new(ErrorCode::StorageError, e.to_string()))?;
    let Some(member) = snapshot.members.iter().find(|m| m.id == caller) else {
        return Err(ApiError::new(
            ErrorCode::NotAuthorized,
            "caller is not a member of this organization",
        ));
    };
    let is_active = match member.kind {
        MemberKind::Person => true,
        MemberKind::Agent => member
            .agent
            .as_ref()
            .is_some_and(|a| a.status == AgentStatus::Active),
        _ => false,
    };
    if !is_active {
        return Err(ApiError::new(
            ErrorCode::NotAuthorized,
            "inactive or paused employees cannot perform this operation",
        ));
    }
    Ok(())
}

/// Auto-detects supported CLI runtimes on the current office host.
pub(crate) fn detect_office_cli_runtimes(
    runtimes: Option<&RuntimeRegistry>,
    installed_only: bool,
) -> Vec<DetectedCliRuntime> {
    let env_path = std::env::var_os("PATH");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    detect_office_cli_runtimes_from(
        runtimes,
        None,
        env_path.as_deref(),
        home.as_deref(),
        installed_only,
    )
}

/// Pure testable variant of [`detect_office_cli_runtimes`] with explicit search path / `PATH` /
/// `HOME` inputs.
pub(crate) fn detect_office_cli_runtimes_from(
    runtimes: Option<&RuntimeRegistry>,
    explicit_search_path: Option<&str>,
    env_path: Option<&OsStr>,
    home: Option<&Path>,
    installed_only: bool,
) -> Vec<DetectedCliRuntime> {
    let populated_registry = runtimes.filter(|reg| reg.adapters().next().is_some());
    KNOWN_CLI_RUNTIMES
        .iter()
        .filter_map(|rt| {
            let found = match populated_registry {
                Some(reg) => reg
                    .resolve(rt.id)
                    .ok()
                    .and_then(|adapter| reg.resolve_binary(&*adapter, explicit_search_path).ok()),
                None => find_binary_on_host(rt.binary_name, explicit_search_path, env_path, home),
            };
            let installed = found.is_some();
            if installed_only && !installed {
                return None;
            }
            Some(DetectedCliRuntime {
                runtime_id: rt.id.to_owned(),
                display_name: rt.display_name.to_owned(),
                binary_name: rt.binary_name.to_owned(),
                protocol: rt.protocol.to_owned(),
                provider_type: rt.provider_type.to_owned(),
                installed,
                binary_path: found.map(|p| p.display().to_string()),
            })
        })
        .collect()
}

fn fallback_user_bin_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = home.filter(|h| h.is_absolute()) {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".bun/bin"));
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    dirs
}

fn find_binary_on_host(
    binary: &str,
    explicit_search_path: Option<&str>,
    env_path: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let primary: Vec<PathBuf> = match explicit_search_path {
        Some(raw) => std::env::split_paths(raw).collect(),
        None => env_path
            .map(std::env::split_paths)
            .into_iter()
            .flatten()
            .collect(),
    };
    if let Some(found) = org_platform::fs::find_safe_executable_in_dirs(primary, binary) {
        return Some(found);
    }
    if explicit_search_path.is_none() {
        return org_platform::fs::find_safe_executable_in_dirs(
            fallback_user_bin_dirs(home),
            binary,
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::Arc;

    use org_agent_runtime::{
        AgentRuntime, Capabilities, CostBasis, ImageInputMode, LaunchContext, LaunchPlan,
        MidTurnDelivery, PlanError, Probe, ProbeContext, ProbeOutput, ProbeResult, ProbeRun,
        RuntimeId, Session, SessionSpec, Unavailable, UsageScope, VersionRange,
    };
    use org_office::{Office, TestOffice};
    use org_proto::runtimes::ProviderCliRuntimesList;
    use org_proto::{Call, Outcome, Request};
    use serde_json::json;

    use super::*;
    use crate::provider_calls::dispatch_provider_pool_rpc;

    struct FakeAdapter {
        id: &'static str,
        bin: &'static str,
    }

    impl AgentRuntime for FakeAdapter {
        fn id(&self) -> RuntimeId {
            RuntimeId::try_from(self.id).unwrap()
        }
        fn binary_name(&self) -> &'static str {
            self.bin
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                mid_turn_delivery: MidTurnDelivery::None,
                image_input: ImageInputMode::StagedFileOnly,
                interrupt_in_band: false,
                idle_interrupt_ends_turn: false,
                approval_bridge: false,
                deny_message_reaches_model: false,
                runtime_cancels_approvals: false,
                unsolicited_turns: false,
                session_id_known_up_front: false,
                resume_ignores_cwd: false,
                resume_applies_instructions: false,
                native_resume_scope: org_agent_runtime::NativeResumeScope::SameHarnessApiKey,
                reads_workspace_instruction_files: false,
                tools_detach_from_group: false,
                take_over: false,
                enforces_writable_roots: false,
                enforces_deny_write: false,
                enforces_deny_read: false,
                enforces_unix_socket_allowlist: false,
                enforces_tool_allowlist: false,
                enforces_deny_rules: false,
                usage_scope: UsageScope::TurnDelta,
                cost: CostBasis::ListPriceEstimate,
                enforces_tested_versions: false,
                tested_versions: VersionRange {
                    min: "1.0.0".into(),
                    max: "1.0.0".into(),
                },
            }
        }
        fn plan_session(
            &self,
            _spec: &SessionSpec,
            _ctx: &LaunchContext,
        ) -> Result<(LaunchPlan, Box<dyn Session>), PlanError> {
            Err(PlanError::Unsupported("fake"))
        }
        fn plan_take_over(
            &self,
            _spec: &SessionSpec,
            _ctx: &LaunchContext,
            _cols: u16,
            _rows: u16,
        ) -> Result<LaunchPlan, PlanError> {
            Err(PlanError::Unsupported("fake"))
        }
        fn plan_probe(&self, _probe: Probe, _ctx: &ProbeContext) -> Option<ProbeRun> {
            None
        }
        fn parse_probe(&self, _probe: Probe, _out: &ProbeOutput) -> ProbeResult {
            ProbeResult::Unavailable {
                reason: Unavailable::NotInstalled,
            }
        }
    }

    fn write_exec(path: &Path, mode: u32) {
        fs::write(path, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn detects_safe_executables_filters_installed_only_and_rejects_unsafe_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bin_dir = root.join("bin");
        let home = root.join("home");
        let local_bin = home.join(".local/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&local_bin).unwrap();

        write_exec(&bin_dir.join("claude"), 0o755);
        // Non-executable file and directory must never be reported as installed.
        write_exec(&bin_dir.join("codex"), 0o644);
        fs::create_dir_all(bin_dir.join("agy")).unwrap();
        // Fallback user-local bin dir finds `gemini`.
        write_exec(&local_bin.join("gemini"), 0o755);

        let all = detect_office_cli_runtimes_from(
            None,
            None,
            Some(bin_dir.as_os_str()),
            Some(&home),
            false,
        );
        assert_eq!(all.len(), KNOWN_CLI_RUNTIMES.len());
        let installed_ids: Vec<&str> = all
            .iter()
            .filter(|r| r.installed)
            .map(|r| r.runtime_id.as_str())
            .collect();
        assert_eq!(installed_ids, vec!["claude", "gemini"]);
        assert_eq!(
            all[0].binary_path.as_deref(),
            Some(bin_dir.join("claude").to_str().unwrap())
        );
        assert!(all
            .iter()
            .find(|r| r.runtime_id == "codex")
            .unwrap()
            .binary_path
            .is_none());
        assert!(all
            .iter()
            .find(|r| r.runtime_id == "agy")
            .unwrap()
            .binary_path
            .is_none());

        let only = detect_office_cli_runtimes_from(
            None,
            None,
            Some(bin_dir.as_os_str()),
            Some(&home),
            true,
        );
        assert_eq!(only.len(), 2);
        assert!(only.iter().all(|r| r.installed && r.binary_path.is_some()));
    }

    #[test]
    fn populated_registry_honors_overrides_and_fails_closed_for_broken_override_or_unregistered() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bin_dir = root.join("bin");
        let custom_dir = root.join("custom");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&custom_dir).unwrap();

        let custom_claude = custom_dir.join("claude-pinned");
        write_exec(&custom_claude, 0o755);
        write_exec(&bin_dir.join("codex"), 0o755);
        write_exec(&bin_dir.join("agy"), 0o755);

        let mut reg = RuntimeRegistry::empty();
        reg.register(
            Arc::new(FakeAdapter {
                id: "claude",
                bin: "claude",
            }),
            Some(custom_claude.clone()),
        );
        // Broken explicit override for `codex` must fail closed even though `bin_dir/codex` exists.
        reg.register(
            Arc::new(FakeAdapter {
                id: "codex",
                bin: "codex",
            }),
            Some(custom_dir.join("missing-codex")),
        );

        let detected = detect_office_cli_runtimes_from(
            Some(&reg),
            Some(bin_dir.to_str().unwrap()),
            None,
            None,
            false,
        );
        assert_eq!(detected.len(), KNOWN_CLI_RUNTIMES.len());
        let claude = detected.iter().find(|r| r.runtime_id == "claude").unwrap();
        assert!(claude.installed);
        assert_eq!(claude.binary_path.as_deref(), custom_claude.to_str());
        // Broken override fails closed without falling back to `bin_dir/codex`.
        let codex = detected.iter().find(|r| r.runtime_id == "codex").unwrap();
        assert!(!codex.installed);
        assert!(codex.binary_path.is_none());
        // Unregistered adapter in populated registry is reported not installed.
        let agy = detected.iter().find(|r| r.runtime_id == "agy").unwrap();
        assert!(!agy.installed);
        assert!(agy.binary_path.is_none());
    }

    #[test]
    fn provider_cli_runtimes_rpc_enforces_active_member_and_returns_office_id() {
        let office = Office::for_test(TestOffice::default());
        let owner = office.owner_member_id().to_owned();

        let req = Request {
            id: 41,
            method: ProviderCliRuntimesList::METHOD.into(),
            params: json!({}),
            principal: None,
        };

        // Unbound caller -> NotBound.
        let unbound = dispatch_provider_pool_rpc(&office, None, None, None, &req).unwrap();
        match unbound.outcome {
            Outcome::Error(err) => assert_eq!(err.code, ErrorCode::NotBound),
            other => panic!("expected not_bound, got {other:?}"),
        }

        // Unknown caller -> NotAuthorized.
        let unknown = dispatch_provider_pool_rpc(
            &office,
            None,
            None,
            Some("0193a5c0-0000-7000-8000-000000000099"),
            &req,
        )
        .unwrap();
        match unknown.outcome {
            Outcome::Error(err) => assert_eq!(err.code, ErrorCode::NotAuthorized),
            other => panic!("expected not_authorized, got {other:?}"),
        }

        // Active owner -> succeeds with office_id and all 6 canonical runtime rows.
        let ok = dispatch_provider_pool_rpc(&office, None, None, Some(&owner), &req).unwrap();
        let decoded = ok
            .into_result::<ProviderCliRuntimesList>()
            .expect("active owner succeeds");
        assert_eq!(decoded.office_id, office.info().office_id);
        assert_eq!(decoded.runtimes.len(), KNOWN_CLI_RUNTIMES.len());

        // Unknown field in params is rejected (deny_unknown_fields).
        let bad_req = Request {
            id: 42,
            method: ProviderCliRuntimesList::METHOD.into(),
            params: json!({"extra": true}),
            principal: None,
        };
        let bad = dispatch_provider_pool_rpc(&office, None, None, Some(&owner), &bad_req).unwrap();
        match bad.outcome {
            Outcome::Error(err) => assert_eq!(err.code, ErrorCode::InvalidRequest),
            other => panic!("expected invalid_request, got {other:?}"),
        }
    }
}
