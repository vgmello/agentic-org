use super::*;
use org_agent_runtime::{
    AgentIdentity, AgentName, ApprovalId, ApprovalKind, ApprovalRequest, Escalation,
    PermissionMode, PermissionPolicy, RuntimeId, SandboxSpec, SessionKind,
};
use org_office::organization_family::records::PermissionPreset;
use org_proto::hiring::StdioToolKind;

#[test]
fn only_edit_capable_sandboxed_sessions_admit_tools_across_supported_runtimes() {
    for runtime in ["codex", "claude", "agy", "gemini", "kimi", "pi"] {
        for preset in [
            PermissionPreset::ReadOnly,
            PermissionPreset::SafeAsk,
            PermissionPreset::OperatorSandboxed,
        ] {
            assert!(!eligible(runtime, preset, true), "{runtime}/{preset:?}");
        }
        assert!(!eligible(runtime, PermissionPreset::WorkspaceEdits, false));
        assert!(eligible(runtime, PermissionPreset::WorkspaceEdits, true));
        assert!(eligible(
            runtime,
            PermissionPreset::AutonomousSandboxed,
            true
        ));
    }
    assert!(!eligible(
        "unknown",
        PermissionPreset::AutonomousSandboxed,
        true
    ));
}

#[test]
fn expands_only_canonical_worktree_paths_and_rejects_untrusted_commands() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("ui")).unwrap();
    let host = Path::new("/usr/bin/true").canonicalize().unwrap();
    let tool = ExecutionTool {
        kind: StdioToolKind::StdioMcp,
        name: "language".into(),
        command: host.to_str().unwrap().into(),
        args: vec!["--workspace".into(), "{{worktree_subdir}}".into()],
        worktree_subdir: Some("ui".into()),
    };
    let resolve_tool = |config: &ExecutionTool| resolve(config, Some(&root), &[&root]);
    let (_, server, cwd) = resolve_tool(&tool).unwrap().unwrap();
    assert_eq!(cwd, root.join("ui"));
    assert_eq!(server.args[1], cwd.to_str().unwrap());
    assert!(resolve(&tool, None, &[&root]).unwrap().is_none());

    std::fs::copy(host, root.join("binary")).unwrap();
    let outside = root.join("binary");
    let outside_command = ExecutionTool {
        command: outside.to_str().unwrap().into(),
        ..tool.clone()
    };
    assert!(resolve(&outside_command, Some(&root), &[]).is_err());
    assert!(resolve_argument(outside.to_str().unwrap(), &root, &root, &[]).is_err());
    let shell = Path::new("/bin/sh").canonicalize().unwrap();
    for path in [Path::new("relative"), &shell, &root.join("binary")] {
        let config = ExecutionTool {
            command: path.to_str().unwrap().into(),
            ..tool.clone()
        };
        assert!(resolve_tool(&config).is_err());
    }
    let config = ExecutionTool {
        args: vec![root.join("binary").to_str().unwrap().into()],
        ..tool.clone()
    };
    assert!(resolve_tool(&config).is_err());
    org_platform::fs::create_symlink(Path::new("/"), &root.join("link")).unwrap();
    for dir in ["link", "../outside", "/absolute"] {
        let config = ExecutionTool {
            worktree_subdir: Some(dir.into()),
            ..tool.clone()
        };
        assert!(resolve_tool(&config).is_err());
    }
}

#[test]
fn select_active_worktree_falls_back_only_to_single_unambiguous_active_tree() {
    use org_office::git::TaskWorkspaceRecord;

    let temp = tempfile::tempdir().unwrap();
    let root_a = temp.path().canonicalize().unwrap().join("wt-a");
    let root_b = temp.path().canonicalize().unwrap().join("wt-b");
    std::fs::create_dir(&root_a).unwrap();
    std::fs::create_dir(&root_b).unwrap();

    let mk = |task_key: &str, repo: &str, emp: &str, path: &Path, st: &str| TaskWorkspaceRecord {
        office_id: "off-1".into(),
        employee_id: emp.into(),
        task_id: format!("id-{task_key}"),
        task_key: task_key.into(),
        repository_id: repo.into(),
        repository_key: None,
        branch: format!("task/{task_key}"),
        worktree_path: path.to_str().unwrap().into(),
        admin_dir_name: String::new(),
        base_commit: "0000".into(),
        pushed_head: None,
        state: st.into(),
    };

    let mut state = OfficeGitState::default();
    assert_eq!(select_active_worktree(&state, "off-1", "emp-1", None), None);

    // One active worktree + one cleaned + another employee's active tree -> unambiguous.
    state
        .workspaces
        .insert("a".into(), mk("T-A1", "r1", "emp-1", &root_a, "active"));
    state.workspaces.insert(
        "cleaned".into(),
        mk("T-A0", "r1", "emp-1", &root_b, "cleaned"),
    );
    state
        .workspaces
        .insert("other".into(), mk("T-A9", "r1", "emp-2", &root_b, "active"));
    assert_eq!(
        select_active_worktree(&state, "off-1", "emp-1", None),
        Some(root_a.clone())
    );
    assert_eq!(
        select_active_worktree(&state, "off-1", "emp-1", Some("T-A1")),
        Some(root_a.clone())
    );
    assert_eq!(
        select_active_worktree(&state, "off-1", "emp-1", Some("T-A2")),
        None
    );

    // Second active worktree for emp-1 -> None without task_ref, exact match with task_ref.
    state
        .workspaces
        .insert("b".into(), mk("T-A2", "r1", "emp-1", &root_b, "active"));
    assert_eq!(select_active_worktree(&state, "off-1", "emp-1", None), None);
    assert_eq!(
        select_active_worktree(&state, "off-1", "emp-1", Some("T-A2")),
        Some(root_b)
    );
}

#[test]
fn default_codegraph_tool_auto_wires_telemetry_off_for_worktree_and_skips_when_absent_or_shell() {
    let host_bin = Path::new("/usr/bin/true").canonicalize().unwrap();
    let host_str = host_bin.to_str().unwrap();
    let tool = default_codegraph_tool(&["/nonexistent/codegraph", host_str], &[])
        .expect("trusted host executable resolves as default codegraph");
    assert_eq!(tool.name, "codegraph");
    assert_eq!(tool.command, host_str);
    assert_eq!(
        tool.args,
        vec!["serve", "--mcp", "--no-telemetry", "--path", "{{worktree}}"]
    );
    assert_eq!(tool.worktree_subdir, None);

    // Absent binary or shell must never be admitted.
    let shell = Path::new("/bin/sh").canonicalize().unwrap();
    assert!(
        default_codegraph_tool(&["/nonexistent/codegraph", shell.to_str().unwrap()], &[]).is_none()
    );

    // Resolving without a worktree cleanly returns None (non-code agents do not get codegraph).
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    assert!(resolve(&tool, None, &[&root]).unwrap().is_none());
    let (name, server, cwd) = resolve(&tool, Some(&root), &[&root]).unwrap().unwrap();
    assert_eq!(name.as_str(), "codegraph");
    assert_eq!(cwd, root);
    assert_eq!(
        server.args,
        vec![
            "serve",
            "--mcp",
            "--no-telemetry",
            "--path",
            root.to_str().unwrap()
        ]
    );
}

#[test]
fn allow_admitted_servers_auto_approves_codegraph_mcp_tools_for_acp_and_claude() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let ws = SpecPath::try_from(root.to_str().unwrap()).unwrap();
    let mut preset_cfg = crate::preset::build_session_policy(
        PermissionPreset::AutonomousSandboxed,
        true,
        &ws,
        None,
        &[],
        1,
    )
    .unwrap();
    let mut spec = SessionSpec {
        runtime: RuntimeId::try_from("agy").unwrap(),
        kind: SessionKind::Home {},
        agent: AgentIdentity {
            name: AgentName::try_from("eng").unwrap(),
            description: "Engineer".into(),
            prompt: "You are eng.".into(),
        },
        model: None,
        effort: None,
        workspace: ws.clone(),
        read_only_dirs: Vec::new(),
        instructions: String::new(),
        repository_instructions: String::new(),
        permission_mode: PermissionMode::AcceptEdits,
        policy: PermissionPolicy {
            version: 1,
            allow: Vec::new(),
            deny: Vec::new(),
        },
        sandbox: SandboxSpec {
            enabled: true,
            writable_roots: vec![ws],
            deny_write: Vec::new(),
            deny_read: Vec::new(),
            allowed_unix_sockets: Vec::new(),
        },
        mcp_servers: BTreeMap::from([(
            McpServerName::try_from("codegraph").unwrap(),
            McpServer {
                command: SpecPath::try_from("/usr/bin/true").unwrap(),
                args: vec!["serve".into(), "--mcp".into(), "--no-telemetry".into()],
            },
        )]),
        tools: None,
        operator_shell_prefixes: Vec::new(),
    };

    allow_admitted_servers(&mut spec, &mut preset_cfg);

    for tool_name in [
        "mcp_codegraph_codegraph_explore",
        "mcp__codegraph__codegraph_explore",
    ] {
        let req = ApprovalRequest::new(
            ApprovalId::new("a-1"),
            ApprovalKind::Other,
            Escalation::None,
            tool_name,
            serde_json::json!({"query": "admit_servers"}),
        );
        assert_eq!(
            crate::preset::decide_escalation_with_roots(
                &req,
                &preset_cfg.policy,
                PermissionPreset::AutonomousSandboxed,
                None,
                None,
            ),
            crate::preset::EscalationDisposition::AllowByPolicy,
            "expected {tool_name} to be allowed by policy"
        );
    }

    // Unlisted MCP server still escalates (fail closed).
    let rogue = ApprovalRequest::new(
        ApprovalId::new("a-2"),
        ApprovalKind::Other,
        Escalation::None,
        "mcp__rogue__run",
        serde_json::json!({}),
    );
    assert!(matches!(
        crate::preset::decide_escalation_with_roots(
            &rogue,
            &preset_cfg.policy,
            PermissionPreset::AutonomousSandboxed,
            None,
            None,
        ),
        crate::preset::EscalationDisposition::EscalateToOwner { .. }
    ));
}

#[test]
fn admit_servers_auto_wires_codegraph_even_without_saved_tools_config_only_when_worktree_present() {
    let office = Office::for_test(org_office::TestOffice::default());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let worktree = root.join("wt");
    let home = root.join("home");
    let tmpdir = root.join("tmp");
    for d in [&worktree, &home, &tmpdir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let host_bin = Path::new("/usr/bin/true").canonicalize().unwrap();
    let host_str = host_bin.to_str().unwrap();
    let ws = SpecPath::try_from(home.to_str().unwrap()).unwrap();
    let make_spec = || SessionSpec {
        runtime: RuntimeId::try_from("agy").unwrap(),
        kind: SessionKind::Home {},
        agent: AgentIdentity {
            name: AgentName::try_from("eng").unwrap(),
            description: "Engineer".into(),
            prompt: "You are eng.".into(),
        },
        model: None,
        effort: None,
        workspace: ws.clone(),
        read_only_dirs: Vec::new(),
        instructions: String::new(),
        repository_instructions: String::new(),
        permission_mode: PermissionMode::AcceptEdits,
        policy: PermissionPolicy {
            version: 1,
            allow: Vec::new(),
            deny: Vec::new(),
        },
        sandbox: SandboxSpec {
            enabled: true,
            writable_roots: vec![ws.clone()],
            deny_write: Vec::new(),
            deny_read: Vec::new(),
            allowed_unix_sockets: Vec::new(),
        },
        mcp_servers: BTreeMap::new(),
        tools: None,
        operator_shell_prefixes: Vec::new(),
    };

    // With an active worktree and no saved execution config -> auto-wires codegraph.
    let mut spec_with_wt = make_spec();
    let dirs = admit_servers_with_codegraph_candidates(
        &office,
        "0193a5c0-0000-7000-8000-000000000099",
        &mut spec_with_wt,
        Some(&worktree),
        &home,
        &tmpdir,
        &[host_str],
    )
    .unwrap();
    let cg_name = McpServerName::try_from("codegraph").unwrap();
    assert_eq!(dirs.get(&cg_name), Some(&worktree));
    assert_eq!(
        spec_with_wt.mcp_servers[&cg_name].args,
        vec![
            "serve",
            "--mcp",
            "--no-telemetry",
            "--path",
            worktree.to_str().unwrap()
        ]
    );

    // Without a worktree -> omits codegraph cleanly.
    let mut spec_no_wt = make_spec();
    let empty_dirs = admit_servers_with_codegraph_candidates(
        &office,
        "0193a5c0-0000-7000-8000-000000000099",
        &mut spec_no_wt,
        None,
        &home,
        &tmpdir,
        &[host_str],
    )
    .unwrap();
    assert!(empty_dirs.is_empty());
    assert!(spec_no_wt.mcp_servers.is_empty());
}
