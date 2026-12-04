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
