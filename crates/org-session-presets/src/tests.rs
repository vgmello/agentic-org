//! Standalone unit tests for `org-session-presets`.

use org_agent_runtime::{
    ApprovalId, ApprovalKind, ApprovalRequest, Escalation, PathPattern, PermissionMode, SpecPath,
    ToolCapability,
};
use org_office::organization_family::records::PermissionPreset;
use serde_json::json;

use crate::{
    build_grants_summary, build_session_policy, decide_escalation_with_roots, parse_preset,
    EscalationDisposition,
};

#[test]
fn presets_refuse_bypass_and_enforce_sandbox_and_denies() {
    assert!(parse_preset("bypassPermissions").is_err());
    assert_eq!(parse_preset("safe_ask").unwrap(), PermissionPreset::SafeAsk);

    let ws = SpecPath::try_from("/tmp/preset-ws").unwrap();
    let office_glob = PathPattern::try_from("/tmp/office/**").unwrap();
    let cfg = build_session_policy(
        PermissionPreset::WorkspaceEdits,
        true,
        &ws,
        None,
        std::slice::from_ref(&office_glob),
        1,
    )
    .unwrap();
    assert_eq!(cfg.permission_mode, PermissionMode::AcceptEdits);
    assert!(cfg.sandbox.enabled);

    let mut bypass_req = ApprovalRequest::new(
        ApprovalId::new("req-1"),
        ApprovalKind::Command,
        Escalation::SandboxBypass,
        "Bash",
        json!({ "command": "ls" }),
    );
    bypass_req.capability = Some(ToolCapability::Shell);
    assert!(matches!(
        decide_escalation_with_roots(&bypass_req, &cfg.policy, cfg.preset, None, None),
        EscalationDisposition::AutoDeny { .. }
    ));

    let summary = build_grants_summary("emp-1", &cfg, &[]);
    assert_eq!(summary.permission_preset, "workspace_edits");
    assert!(summary.sandbox_enabled);
}

#[test]
fn agent_os_is_pre_allowed_in_ask_and_plan_but_nothing_else() {
    let ws = SpecPath::try_from("/tmp/preset-ws").unwrap();
    for preset in [PermissionPreset::SafeAsk, PermissionPreset::ReadOnly] {
        let cfg = build_session_policy(preset, true, &ws, None, &[], 1).unwrap();
        let decide = |command: &str| {
            let mut req = ApprovalRequest::new(
                ApprovalId::new("req"),
                ApprovalKind::Command,
                Escalation::None,
                "Bash",
                json!({ "command": command }),
            );
            req.capability = Some(ToolCapability::Shell);
            decide_escalation_with_roots(&req, &cfg.policy, cfg.preset, None, None)
        };
        assert_eq!(decide("agent-os"), EscalationDisposition::AllowByPolicy);
        assert_eq!(
            decide("agent-os task list"),
            EscalationDisposition::AllowByPolicy
        );
        for other in ["ls", "agent-os task list && rm -rf /tmp/x"] {
            assert!(
                matches!(decide(other), EscalationDisposition::EscalateToOwner { .. }),
                "{preset:?} must not pre-allow `{other}`"
            );
        }
    }
}

#[test]
fn operator_shell_accepts_literal_quoted_arguments_and_denies_other_commands() {
    let ws = SpecPath::try_from("/tmp/preset-ws").unwrap();
    let preset = PermissionPreset::OperatorSandboxed;
    let cfg = build_session_policy(preset, true, &ws, None, &[], 1).unwrap();
    let decide = |command: &str, escalation| {
        let mut req = ApprovalRequest::new(
            ApprovalId::new("operator-shell"),
            ApprovalKind::Command,
            escalation,
            "run_command",
            json!({ "CommandLine": command }),
        );
        req.capability = Some(ToolCapability::Shell);
        decide_escalation_with_roots(
            &req,
            &cfg.policy,
            preset,
            cfg.allowed_tools.as_deref(),
            None,
        )
    };

    for command in [
        "agent-os msg reply --body \"first line\n\nsecond line\"",
        "agent-os msg reply --body 'first line\nsecond line; & | < >'",
        r#"agent-os ui present --title "Inbox triage & task proposal" --input-json '{"label":"Review A & B"}'"#,
        r#"agent-os msg reply --body "a; b & c | d < e > f""#,
    ] {
        assert_eq!(
            decide(command, Escalation::None),
            EscalationDisposition::AllowByPolicy,
            "{command:?}"
        );
    }

    for command in [
        "ls",
        "agent-os-other",
        "agent-os inbox\nagent-os inbox",
        "agent-os inbox && agent-os inbox",
        "agent-os inbox || agent-os inbox",
        "agent-os inbox; agent-os inbox",
        "agent-os inbox | agent-os inbox",
        "agent-os inbox > output",
        "agent-os inbox < input",
        "agent-os inbox (word)",
        "agent-os inbox $VALUE",
        r#"agent-os inbox "$VALUE""#,
        r#"agent-os inbox "`word`""#,
        r#"agent-os inbox "a\b""#,
        r#"agent-os inbox "a!b""#,
        "agent-os inbox 'unclosed",
        "agent-os inbox \"unclosed",
    ] {
        for escalation in [
            Escalation::None,
            Escalation::PermissionChange,
            Escalation::Unknown,
        ] {
            assert!(
                matches!(decide(command, escalation), EscalationDisposition::AutoDeny { reason } if reason.contains("agent-os")),
                "{command:?}, {escalation:?}"
            );
        }
    }
    for escalation in [Escalation::PermissionChange, Escalation::Unknown] {
        assert!(matches!(
            decide("agent-os task list", escalation),
            EscalationDisposition::EscalateToOwner { .. }
        ));
    }
}

#[test]
fn task349_fixed_git_path_dirs_are_write_denied_and_refused_as_writable_roots_on_macos_and_linux() {
    use org_platform::confinement::{
        fixed_git_path_dirs, LINUX_FIXED_GIT_PATH_DIRS, MACOS_FIXED_GIT_PATH_DIRS,
    };

    let ws = SpecPath::try_from("/tmp/preset-ws-task349").unwrap();

    // 1. Both macOS (`/opt/homebrew/bin`, `/usr/local/bin`, `/usr/bin`, `/bin`) and Linux
    //    (`/usr/local/bin`, `/usr/bin`, `/bin`) fixed git PATH sets produce write-only denies
    //    that block Edit/FileChange in the approval bridge while keeping reads allowed.
    for (os_label, dirs) in [
        ("macos", MACOS_FIXED_GIT_PATH_DIRS),
        ("linux", LINUX_FIXED_GIT_PATH_DIRS),
    ] {
        let mut cfg = build_session_policy(
            PermissionPreset::AutonomousSandboxed,
            true,
            &ws,
            None,
            &[],
            1,
        )
        .unwrap();
        crate::append_fixed_git_path_write_denies(
            &mut cfg.policy.deny,
            &mut cfg.sandbox.deny_write,
            dirs,
        );
        for &dir in dirs {
            let glob = format!("{dir}/**");
            assert!(
                cfg.sandbox.deny_write.iter().any(|p| p.as_str() == dir),
                "{os_label}: sandbox.deny_write missing exact `{dir}`"
            );
            assert!(
                cfg.sandbox.deny_write.iter().any(|p| p.as_str() == glob),
                "{os_label}: sandbox.deny_write missing glob `{glob}`"
            );
            assert!(
                !cfg.sandbox
                    .deny_read
                    .iter()
                    .any(|p| p.as_str() == dir || p.as_str() == glob),
                "{os_label}: fixed git PATH dir `{dir}` must remain readable/executable"
            );

            for target in [format!("{dir}/git"), format!("{dir}/ssh")] {
                let mut edit_req = ApprovalRequest::new(
                    ApprovalId::new("edit-fixed-git"),
                    ApprovalKind::FileChange,
                    Escalation::None,
                    "Edit",
                    json!({ "file_path": target }),
                );
                edit_req.capability = Some(ToolCapability::Edit);
                assert!(
                    matches!(
                        decide_escalation_with_roots(
                            &edit_req,
                            &cfg.policy,
                            cfg.preset,
                            None,
                            None
                        ),
                        EscalationDisposition::AutoDeny { .. }
                    ),
                    "{os_label}: write to `{target}` must be AutoDeny even with writable_roots=None"
                );
            }

            let mut read_req = ApprovalRequest::new(
                ApprovalId::new("read-fixed-git"),
                ApprovalKind::Other,
                Escalation::None,
                "Read",
                json!({ "file_path": format!("{dir}/git") }),
            );
            read_req.capability = Some(ToolCapability::Read);
            assert_eq!(
                decide_escalation_with_roots(&read_req, &cfg.policy, cfg.preset, None, None),
                EscalationDisposition::AllowByPolicy,
                "{os_label}: read of `{dir}/git` must stay allowed"
            );
        }
    }

    // 2. Fail closed if workspace or an extra worktree writable root overlaps any fixed git dir.
    for bad_ws in fixed_git_path_dirs().iter().copied().chain(["/", "/usr"]) {
        let bad_spec = SpecPath::try_from(bad_ws).unwrap();
        assert!(
            matches!(
                build_session_policy(
                    PermissionPreset::AutonomousSandboxed,
                    true,
                    &bad_spec,
                    None,
                    &[],
                    1,
                ),
                Err(crate::PresetError::InvalidPath(_))
            ),
            "workspace `{bad_ws}` overlapping fixed git PATH must fail closed"
        );
    }

    let mut cfg = build_session_policy(
        PermissionPreset::AutonomousSandboxed,
        true,
        &ws,
        None,
        &[],
        1,
    )
    .unwrap();
    let bad_roots: Vec<SpecPath> = fixed_git_path_dirs()
        .iter()
        .copied()
        .chain(["/usr"])
        .map(|p| SpecPath::try_from(p).unwrap())
        .collect();
    crate::apply_worktree_sandbox_rules(&mut cfg, &bad_roots, &[]);
    for bad in &bad_roots {
        assert!(
            !cfg.sandbox.writable_roots.contains(bad),
            "apply_worktree_sandbox_rules must never grant `{}` writable",
            bad.as_str()
        );
    }
}
