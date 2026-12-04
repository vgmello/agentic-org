//! Linux `bwrap` confinement tests for Codex (`TASK-333.92`): verifies that Codex opts into
//! mount-mask directory pre-creation, sibling staleness tracking, and absent-path deny pruning
//! while preserving its binary shell/edit capability gates (`AutonomousSandboxed`,
//! `WorkspaceEdits`) and keeping fail-closed enforcement on `SafeAsk`, `ReadOnly`, explicit shell
//! denies, unsandboxed specs, and Claude approval-bridge narrowing.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use org_agent_runtime::{
    CommandPrefix, LaunchContext, PathPattern, PermissionMode, PermissionPolicy, Rule, RuleScope,
    RuleTool, RuntimeHostProfile, SandboxSpec, ToolCapability,
};

use super::*;
use crate::manager::{
    LocalOsSandbox, SandboxConfinementMode, SandboxPlan, SandboxPrepareContext, SandboxRunner,
};

struct CodexBwrapFixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    rt_dir: PathBuf,
    tmp_dir: PathBuf,
    existing_secret: PathBuf,
    absent_hooks: PathPattern,
    absent_docker: PathPattern,
    existing_glob: PathPattern,
}

impl CodexBwrapFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let home = base.join("home");
        let rt_dir = base.join("rt");
        let tmp_dir = base.join("tmp");
        let existing_secret = base.join("existing-secret");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&rt_dir).unwrap();
        fs::create_dir_all(&tmp_dir).unwrap();
        fs::create_dir_all(&existing_secret).unwrap();
        let absent_hooks =
            PathPattern::try_from(format!("{}/.git/hooks/**", home.display()).as_str()).unwrap();
        let absent_docker =
            PathPattern::try_from("/var/run/nonexistent-docker-333-92.sock").unwrap();
        let existing_glob =
            PathPattern::try_from(format!("{}/**", existing_secret.display()).as_str()).unwrap();
        Self {
            _dir: dir,
            home,
            rt_dir,
            tmp_dir,
            existing_secret,
            absent_hooks,
            absent_docker,
            existing_glob,
        }
    }

    fn spec(
        &self,
        runtime: &str,
        sandbox_enabled: bool,
        mode: PermissionMode,
        allow: Vec<Rule>,
        extra_deny: Vec<Rule>,
    ) -> SessionSpec {
        let ws = SpecPath::try_from(self.home.to_str().unwrap()).unwrap();
        SessionSpec {
            runtime: RuntimeId::try_from(runtime).unwrap(),
            kind: org_agent_runtime::SessionKind::Home {},
            agent: org_agent_runtime::AgentIdentity {
                name: org_agent_runtime::AgentName::try_from("eng").unwrap(),
                description: "Engineer".into(),
                prompt: "Engineer".into(),
            },
            model: None,
            effort: None,
            workspace: ws.clone(),
            read_only_dirs: Vec::new(),
            instructions: String::new(),
            repository_instructions: String::new(),
            permission_mode: mode,
            policy: PermissionPolicy {
                version: 1,
                allow,
                deny: [
                    Rule {
                        tool: RuleTool::try_from("*").unwrap(),
                        scope: RuleScope::Path(self.absent_hooks.clone()),
                    },
                    Rule {
                        tool: RuleTool::try_from("*").unwrap(),
                        scope: RuleScope::Path(self.absent_docker.clone()),
                    },
                    Rule {
                        tool: RuleTool::try_from("*").unwrap(),
                        scope: RuleScope::Path(self.existing_glob.clone()),
                    },
                ]
                .into_iter()
                .chain(extra_deny)
                .collect(),
            },
            sandbox: SandboxSpec {
                enabled: sandbox_enabled,
                writable_roots: if matches!(mode, PermissionMode::Plan) {
                    Vec::new()
                } else {
                    vec![ws]
                },
                deny_write: vec![self.absent_hooks.clone(), self.existing_glob.clone()],
                deny_read: vec![self.absent_docker.clone(), self.existing_glob.clone()],
                allowed_unix_sockets: Vec::new(),
            },
            mcp_servers: Default::default(),
            tools: None,
            operator_shell_prefixes: Vec::new(),
        }
    }

    fn codex_ctx(&self) -> LaunchContext {
        LaunchContext {
            runtime_path: PathBuf::from("/usr/local/bin/codex"),
            runtime_version: None,
            runtime_dir: SpecPath::try_from(self.rt_dir.to_str().unwrap()).unwrap(),
            tmpdir: SpecPath::try_from(self.tmp_dir.to_str().unwrap()).unwrap(),
            office_env_names: Vec::new(),
            new_session_id: None,
            resume: None,
            config_dir: None,
        }
    }
}

fn cap_any(cap: ToolCapability) -> Rule {
    Rule {
        tool: RuleTool::try_from(cap.as_rule_token()).unwrap(),
        scope: RuleScope::Any,
    }
}

#[test]
fn task333_92_codex_host_profile_selects_linux_bwrap_without_policy_narrowing() {
    assert!(!RuntimeHostProfile::default().keeps_allow_on_mount_mask_prune);
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let sock_dir = office.durable_root().join("run-sock");
    fs::create_dir_all(&sock_dir).unwrap();
    let office_socket = sock_dir.join("office.sock");
    let me = office.owner_member_id().to_owned();
    let sandbox = LocalOsSandbox;
    let codex = org_agent_runtime_codex::CodexRuntime::new();
    let claude = org_agent_runtime_claude::ClaudeRuntime::new();

    let codex_plan = sandbox
        .prepare_launch(&SandboxPrepareContext {
            office: &office,
            office_socket: &office_socket,
            agent_os_state_roots: &[],
            employee_id: &me,
            sandbox_enabled: true,
            host_profile: codex.host_profile(),
        })
        .unwrap();
    let claude_plan = sandbox
        .prepare_launch(&SandboxPrepareContext {
            office: &office,
            office_socket: &office_socket,
            agent_os_state_roots: &[],
            employee_id: &me,
            sandbox_enabled: true,
            host_profile: claude.host_profile(),
        })
        .unwrap();

    if !org_platform::confinement::unix_socket_path_filter_supported() {
        assert_eq!(codex_plan.mode(), SandboxConfinementMode::LinuxBwrap);
        assert!(codex_plan.prunes_absent_denies());
        assert!(!codex_plan.narrows_policy_on_prune());
        assert!(codex_plan.masked_siblings().is_some());
        assert!(office.folder().join("git-credentials").is_dir());

        assert_eq!(claude_plan.mode(), SandboxConfinementMode::LinuxBwrap);
        assert!(claude_plan.prunes_absent_denies());
        assert!(claude_plan.narrows_policy_on_prune());
    } else {
        assert_eq!(codex_plan.mode(), SandboxConfinementMode::HostNative);
        assert!(!codex_plan.prunes_absent_denies());
        assert_eq!(claude_plan.mode(), SandboxConfinementMode::HostNative);
        assert!(!claude_plan.prunes_absent_denies());
    }

    let unsandboxed = sandbox
        .prepare_launch(&SandboxPrepareContext {
            office: &office,
            office_socket: &office_socket,
            agent_os_state_roots: &[],
            employee_id: &me,
            sandbox_enabled: false,
            host_profile: codex.host_profile(),
        })
        .unwrap();
    assert_eq!(unsandboxed.mode(), SandboxConfinementMode::Unsandboxed);
    assert!(!unsandboxed.prunes_absent_denies());
}

#[test]
fn task333_92_codex_bwrap_pruning_preserves_capability_gates_and_fail_closed_denies() {
    let fx = CodexBwrapFixture::new();
    let sandbox = LocalOsSandbox;
    let codex = org_agent_runtime_codex::CodexRuntime::new();
    let ctx = fx.codex_ctx();
    let codex_plan = SandboxPlan::linux_bwrap(BTreeSet::new())
        .with_narrow_policy_on_prune(!codex.host_profile().keeps_allow_on_mount_mask_prune);
    let existing_exact = fx.existing_secret.display().to_string();

    // 1. AutonomousSandboxed keeps shell + workspace-write while pruning absent paths and
    //    preserving existing secret masks.
    let mut auto_spec = fx.spec(
        "codex",
        true,
        PermissionMode::AcceptEdits,
        vec![
            cap_any(ToolCapability::Edit),
            cap_any(ToolCapability::Shell),
        ],
        Vec::new(),
    );
    sandbox.adapt_session_spec(&codex_plan, &mut auto_spec);
    assert_eq!(auto_spec.permission_mode, PermissionMode::AcceptEdits);
    assert_eq!(auto_spec.policy.allow.len(), 2);
    let (auto_launch, _) = codex.plan_session(&auto_spec, &ctx).unwrap();
    assert!(
        !auto_launch
            .args
            .iter()
            .any(|a| a == "features.shell_tool=false"),
        "AutonomousSandboxed Codex must keep shell enabled: {:?}",
        auto_launch.args
    );
    let auto_fs = auto_launch
        .args
        .iter()
        .find(|a| a.starts_with("permissions.office.filesystem="))
        .expect("office filesystem profile arg");
    assert!(auto_fs.contains(&format!("\"{}\"=\"write\"", fx.home.display())));
    assert!(auto_fs.contains(&format!("\"{existing_exact}\"=\"none\"")));
    assert!(!auto_fs.contains("nonexistent-docker-333-92.sock"));
    assert!(!auto_fs.contains(".git/hooks"));

    // 2. WorkspaceEdits keeps workspace-write while keeping shell disabled.
    let mut edits_spec = fx.spec(
        "codex",
        true,
        PermissionMode::AcceptEdits,
        vec![cap_any(ToolCapability::Edit)],
        Vec::new(),
    );
    sandbox.adapt_session_spec(&codex_plan, &mut edits_spec);
    let (edits_launch, _) = codex.plan_session(&edits_spec, &ctx).unwrap();
    assert!(edits_launch
        .args
        .iter()
        .any(|a| a == "features.shell_tool=false"));
    let edits_fs = edits_launch
        .args
        .iter()
        .find(|a| a.starts_with("permissions.office.filesystem="))
        .expect("office filesystem profile arg");
    assert!(edits_fs.contains(&format!("\"{}\"=\"write\"", fx.home.display())));

    // 3. Explicit CommandPrefix and Any denies survive pruning and disable shell.
    for extra_deny in [
        Rule {
            tool: RuleTool::try_from(ToolCapability::Shell.as_rule_token()).unwrap(),
            scope: RuleScope::CommandPrefix(CommandPrefix::try_from("rm").unwrap()),
        },
        Rule {
            tool: RuleTool::try_from(ToolCapability::Shell.as_rule_token()).unwrap(),
            scope: RuleScope::Any,
        },
    ] {
        let mut denied_shell = fx.spec(
            "codex",
            true,
            PermissionMode::AcceptEdits,
            vec![
                cap_any(ToolCapability::Edit),
                cap_any(ToolCapability::Shell),
            ],
            vec![extra_deny],
        );
        sandbox.adapt_session_spec(&codex_plan, &mut denied_shell);
        let (denied_launch, _) = codex.plan_session(&denied_shell, &ctx).unwrap();
        assert!(denied_launch
            .args
            .iter()
            .any(|a| a == "features.shell_tool=false"));
    }

    // 4. OperatorSandboxed stays read-only with confined operator execpolicy intact after pruning.
    let mut op_spec = fx.spec(
        "codex",
        true,
        PermissionMode::Plan,
        vec![cap_any(ToolCapability::Read)],
        Vec::new(),
    );
    op_spec.operator_shell_prefixes = vec![CommandPrefix::try_from("agent-os").unwrap()];
    op_spec.tools = Some(vec![ToolCapability::Shell.to_tool_name()]);
    sandbox.adapt_session_spec(&codex_plan, &mut op_spec);
    assert_eq!(op_spec.operator_shell_prefixes.len(), 1);
    let (op_launch, _) = codex.plan_session(&op_spec, &ctx).unwrap();
    assert!(
        !op_launch
            .args
            .iter()
            .any(|a| a == "features.shell_tool=false"),
        "OperatorSandboxed Codex must retain confined operator shell: {:?}",
        op_launch.args
    );
    let op_fs = op_launch
        .args
        .iter()
        .find(|a| a.starts_with("permissions.office.filesystem="))
        .expect("office filesystem profile arg");
    assert!(!op_fs.contains("=\"write\""));
    assert!(!op_fs.contains("nonexistent-docker-333-92.sock"));
    assert!(op_launch
        .files
        .iter()
        .any(|f| f.rel_path.as_str().ends_with("office-operator.rules")));

    // 5. SafeAsk and ReadOnly stay read-only with shell disabled.
    for mode in [PermissionMode::Ask, PermissionMode::Plan] {
        let mut ro_spec = fx.spec("codex", true, mode, Vec::new(), Vec::new());
        sandbox.adapt_session_spec(&codex_plan, &mut ro_spec);
        let (ro_launch, _) = codex.plan_session(&ro_spec, &ctx).unwrap();
        assert!(ro_launch
            .args
            .iter()
            .any(|a| a == "features.shell_tool=false"));
        let ro_fs = ro_launch
            .args
            .iter()
            .find(|a| a.starts_with("permissions.office.filesystem="))
            .expect("office filesystem profile arg");
        assert!(
            !ro_fs.contains("=\"write\""),
            "mode {mode:?} must emit zero writable roots: {ro_fs}"
        );
    }

    // 6. Unsandboxed specs never prune and fail closed (shell disabled, read-only).
    let mut unsandboxed_spec = fx.spec(
        "codex",
        false,
        PermissionMode::AcceptEdits,
        vec![
            cap_any(ToolCapability::Edit),
            cap_any(ToolCapability::Shell),
        ],
        Vec::new(),
    );
    sandbox.adapt_session_spec(&SandboxPlan::unsandboxed(), &mut unsandboxed_spec);
    let (unsandboxed_launch, _) = codex.plan_session(&unsandboxed_spec, &ctx).unwrap();
    assert!(unsandboxed_launch
        .args
        .iter()
        .any(|a| a == "features.shell_tool=false"));
    assert!(unsandboxed_launch
        .args
        .iter()
        .any(|a| a == "sandbox_mode=\"read-only\""));

    // 7. Default LinuxBwrap plan (Claude) still narrows allowlist and AcceptEdits -> Ask.
    let mut claude_spec = fx.spec(
        "claude",
        true,
        PermissionMode::AcceptEdits,
        vec![
            cap_any(ToolCapability::Edit),
            cap_any(ToolCapability::Shell),
        ],
        Vec::new(),
    );
    sandbox.adapt_session_spec(&SandboxPlan::linux_bwrap(BTreeSet::new()), &mut claude_spec);
    assert!(claude_spec.policy.allow.is_empty());
    assert_eq!(claude_spec.permission_mode, PermissionMode::Ask);
}

#[test]
fn task333_93_bwrap_pruning_canonicalizes_symlinked_ancestors_without_following_leaf_links() {
    let fx = CodexBwrapFixture::new();
    let base = fx.home.parent().unwrap();
    let real_run = base.join("real-run");
    let linked_var_run = base.join("linked-var-run");
    fs::create_dir_all(real_run.join("dbus")).unwrap();
    fs::create_dir_all(real_run.join("dbus-dir")).unwrap();
    let real_docker = real_run.join("docker.sock");
    let real_dbus = real_run.join("dbus/system_bus_socket");
    fs::write(&real_docker, b"").unwrap();
    fs::write(&real_dbus, b"").unwrap();
    org_platform::fs::create_symlink(&real_run, &linked_var_run).unwrap();

    // Leaf symlink inside `real-run` pointing elsewhere (and dangling): must stay unfollowed.
    let leaf_link = real_run.join("dangling-leaf");
    org_platform::fs::create_symlink(&base.join("does-not-exist-target"), &leaf_link).unwrap();
    let linked_ancestor_leaf_link = linked_var_run.join("dangling-leaf");

    let linked_docker_pat =
        PathPattern::try_from(linked_var_run.join("docker.sock").to_str().unwrap()).unwrap();
    let real_docker_pat = PathPattern::try_from(real_docker.to_str().unwrap()).unwrap();
    let linked_dbus_pat = PathPattern::try_from(
        linked_var_run
            .join("dbus/system_bus_socket")
            .to_str()
            .unwrap(),
    )
    .unwrap();
    let linked_dbus_dir_glob =
        PathPattern::try_from(format!("{}/dbus-dir/**", linked_var_run.display()).as_str())
            .unwrap();
    let linked_leaf_pat =
        PathPattern::try_from(linked_ancestor_leaf_link.to_str().unwrap()).unwrap();

    let mut spec = fx.spec(
        "codex",
        true,
        PermissionMode::AcceptEdits,
        vec![
            cap_any(ToolCapability::Edit),
            cap_any(ToolCapability::Shell),
        ],
        vec![
            Rule {
                tool: RuleTool::try_from("*").unwrap(),
                scope: RuleScope::Path(linked_docker_pat.clone()),
            },
            Rule {
                tool: RuleTool::try_from("*").unwrap(),
                scope: RuleScope::Path(real_docker_pat.clone()),
            },
            Rule {
                tool: RuleTool::try_from("*").unwrap(),
                scope: RuleScope::Path(linked_dbus_pat.clone()),
            },
            Rule {
                tool: RuleTool::try_from("*").unwrap(),
                scope: RuleScope::Path(linked_dbus_dir_glob.clone()),
            },
            Rule {
                tool: RuleTool::try_from("*").unwrap(),
                scope: RuleScope::Path(linked_leaf_pat.clone()),
            },
        ],
    );
    spec.sandbox.deny_read.extend([
        linked_docker_pat.clone(),
        real_docker_pat.clone(),
        linked_dbus_pat.clone(),
        linked_dbus_dir_glob,
        linked_leaf_pat.clone(),
    ]);
    spec.sandbox
        .deny_write
        .extend([linked_docker_pat.clone(), real_docker_pat]);

    let codex = org_agent_runtime_codex::CodexRuntime::new();
    let plan = SandboxPlan::linux_bwrap(BTreeSet::new())
        .with_narrow_policy_on_prune(!codex.host_profile().keeps_allow_on_mount_mask_prune);
    LocalOsSandbox.adapt_session_spec(&plan, &mut spec);

    let real_docker_str = real_docker.display().to_string();
    let real_dbus_str = real_dbus.display().to_string();
    let real_dbus_dir_str = real_run.join("dbus-dir").display().to_string();
    let real_leaf_str = leaf_link.display().to_string();
    assert_eq!(
        spec.sandbox
            .deny_read
            .iter()
            .filter(|p| p.as_str() == real_docker_str)
            .count(),
        1,
        "symlinked ancestor must resolve and deduplicate in deny_read: {:?}",
        spec.sandbox.deny_read
    );
    assert_eq!(
        spec.sandbox
            .deny_write
            .iter()
            .filter(|p| p.as_str() == real_docker_str)
            .count(),
        1,
        "symlinked ancestor must resolve and deduplicate in deny_write: {:?}",
        spec.sandbox.deny_write
    );
    assert_eq!(
        spec.policy
            .deny
            .iter()
            .filter(|r| matches!(&r.scope, RuleScope::Path(p) if p.as_str() == real_docker_str))
            .count(),
        1,
        "symlinked ancestor must resolve and deduplicate in policy.deny: {:?}",
        spec.policy.deny
    );
    assert!(spec
        .sandbox
        .deny_read
        .iter()
        .all(|p| !p.as_str().contains("linked-var-run")));
    assert!(spec
        .sandbox
        .deny_read
        .iter()
        .any(|p| p.as_str() == real_dbus_str));
    assert!(spec
        .sandbox
        .deny_read
        .iter()
        .any(|p| p.as_str() == real_dbus_dir_str));
    assert!(
        spec.sandbox
            .deny_read
            .iter()
            .any(|p| p.as_str() == real_leaf_str),
        "leaf symlink must stay unfollowed under canonical ancestor: {:?}",
        spec.sandbox.deny_read
    );

    // Ancestor-only normalization on `policy.deny` must still narrow allowlist/AcceptEdits
    // fail-closed on Claude's default `LinuxBwrap` plan (`narrow_policy_on_prune = true`).
    let mut claude_ancestor_spec = fx.spec(
        "claude",
        true,
        PermissionMode::AcceptEdits,
        vec![cap_any(ToolCapability::Read)],
        Vec::new(),
    );
    claude_ancestor_spec.sandbox.deny_read.clear();
    claude_ancestor_spec.sandbox.deny_write.clear();
    claude_ancestor_spec.policy.deny = vec![Rule {
        tool: RuleTool::try_from("*").unwrap(),
        scope: RuleScope::Path(linked_docker_pat),
    }];
    LocalOsSandbox.adapt_session_spec(
        &SandboxPlan::linux_bwrap(BTreeSet::new()),
        &mut claude_ancestor_spec,
    );
    assert!(claude_ancestor_spec.policy.allow.is_empty());
    assert_eq!(claude_ancestor_spec.permission_mode, PermissionMode::Ask);
    assert!(claude_ancestor_spec
        .policy
        .deny
        .iter()
        .any(|r| matches!(&r.scope, RuleScope::Path(p) if p.as_str() == real_docker_str)));

    let (launch, _) = codex.plan_session(&spec, &fx.codex_ctx()).unwrap();
    let fs_arg = launch
        .args
        .iter()
        .find(|a| a.starts_with("permissions.office.filesystem="))
        .expect("office filesystem profile arg");
    assert!(fs_arg.contains(&format!("\"{real_docker_str}\"=\"none\"")));
    assert!(fs_arg.contains(&format!("\"{real_dbus_str}\"=\"none\"")));
    assert!(fs_arg.contains(&format!("\"{real_dbus_dir_str}\"=\"none\"")));
    assert!(fs_arg.contains(&format!("\"{real_leaf_str}\"=\"none\"")));
    assert!(!fs_arg.contains("linked-var-run"));
    assert!(!fs_arg.contains("does-not-exist-target"));
}

#[test]
fn task333_94_bwrap_pruning_collapses_strict_descendants_of_real_denied_dirs() {
    let fx = CodexBwrapFixture::new();
    let base = fx.home.parent().unwrap();

    // Real directories with nested children matching EU production collisions:
    // `.gemini` -> `.gemini/antigravity-cli/antigravity-oauth-token`,
    // `.codex` -> `.codex/auth.json`,
    // `offices` -> `offices/o1` -> `offices/o1/git-credentials`.
    let dot_gemini = base.join(".gemini");
    let agy_token = dot_gemini.join("antigravity-cli/antigravity-oauth-token");
    fs::create_dir_all(agy_token.parent().unwrap()).unwrap();
    fs::write(&agy_token, b"tok").unwrap();

    let dot_gemini_other = base.join(".gemini-other");
    let sibling_secret = dot_gemini_other.join("secret");
    fs::create_dir_all(&dot_gemini_other).unwrap();
    fs::write(&sibling_secret, b"sib").unwrap();

    let dot_codex = base.join(".codex");
    let codex_auth = dot_codex.join("auth.json");
    fs::create_dir_all(&dot_codex).unwrap();
    fs::write(&codex_auth, b"{}").unwrap();

    let offices = base.join("offices");
    let office_one = offices.join("o1");
    let git_creds = office_one.join("git-credentials");
    fs::create_dir_all(&git_creds).unwrap();

    // Writable-protected dir with nested file, plus a deny_write descendant under a deny_read dir.
    let ro_dir = base.join("ro-dir");
    let ro_nested = ro_dir.join("sub/hooks");
    fs::create_dir_all(ro_nested.parent().unwrap()).unwrap();
    fs::write(&ro_nested, b"").unwrap();
    let dw_under_dr = dot_gemini.join("settings.json");
    fs::write(&dw_under_dr, b"{}").unwrap();

    // Symlinked directory must NOT be treated as a real ancestor directory covering descendants.
    let target_dir = base.join("sym-target");
    let target_file = target_dir.join("secret.txt");
    fs::create_dir_all(&target_dir).unwrap();
    fs::write(&target_file, b"s").unwrap();
    let sym_dir = base.join("sym-dir");
    org_platform::fs::create_symlink(&target_dir, &sym_dir).unwrap();
    let via_sym_file = sym_dir.join("secret.txt");

    let pat = |s: &str| PathPattern::try_from(s).unwrap();
    let mut spec = fx.spec(
        "codex",
        true,
        PermissionMode::AcceptEdits,
        vec![
            cap_any(ToolCapability::Edit),
            cap_any(ToolCapability::Shell),
        ],
        vec![
            Rule {
                tool: RuleTool::try_from("*").unwrap(),
                scope: RuleScope::Path(pat(&format!("{}/**", dot_gemini.display()))),
            },
            Rule {
                tool: RuleTool::try_from("*").unwrap(),
                scope: RuleScope::Path(pat(agy_token.to_str().unwrap())),
            },
        ],
    );
    spec.sandbox.deny_read.extend([
        pat(&format!("{}/**", dot_gemini.display())),
        pat(agy_token.to_str().unwrap()),
        pat(sibling_secret.to_str().unwrap()),
        pat(&format!("{}/**", dot_codex.display())),
        pat(codex_auth.to_str().unwrap()),
        pat(&format!("{}/**", offices.display())),
        pat(&format!("{}/**", office_one.display())),
        pat(&format!("{}/**", git_creds.display())),
        pat(sym_dir.to_str().unwrap()),
        pat(via_sym_file.to_str().unwrap()),
    ]);
    spec.sandbox.deny_write.extend([
        pat(&format!("{}/**", ro_dir.display())),
        pat(ro_nested.to_str().unwrap()),
        pat(dw_under_dr.to_str().unwrap()),
    ]);

    let codex = org_agent_runtime_codex::CodexRuntime::new();
    let plan = SandboxPlan::linux_bwrap(BTreeSet::new())
        .with_narrow_policy_on_prune(!codex.host_profile().keeps_allow_on_mount_mask_prune);
    LocalOsSandbox.adapt_session_spec(&plan, &mut spec);

    let dr: Vec<&str> = spec
        .sandbox
        .deny_read
        .iter()
        .map(PathPattern::as_str)
        .collect();
    let dw: Vec<&str> = spec
        .sandbox
        .deny_write
        .iter()
        .map(PathPattern::as_str)
        .collect();

    // Real ancestors stay; strict concrete descendants are collapsed out of sandbox mounts.
    assert!(dr.contains(&dot_gemini.to_str().unwrap()), "{dr:?}");
    assert!(!dr.contains(&agy_token.to_str().unwrap()), "{dr:?}");
    assert!(dr.contains(&dot_codex.to_str().unwrap()), "{dr:?}");
    assert!(!dr.contains(&codex_auth.to_str().unwrap()), "{dr:?}");
    assert!(dr.contains(&offices.to_str().unwrap()), "{dr:?}");
    assert!(!dr.contains(&office_one.to_str().unwrap()), "{dr:?}");
    assert!(!dr.contains(&git_creds.to_str().unwrap()), "{dr:?}");

    // Sibling prefix dir is never collapsed.
    assert!(dr.contains(&sibling_secret.to_str().unwrap()), "{dr:?}");

    // Symlinked dir stays as a symlink entry and does NOT collapse child resolved into target_dir.
    assert!(dr.contains(&sym_dir.to_str().unwrap()), "{dr:?}");
    assert!(dr.contains(&target_file.to_str().unwrap()), "{dr:?}");

    // deny_write collapses descendants under both deny_write real dirs and deny_read real dirs.
    assert!(dw.contains(&ro_dir.to_str().unwrap()), "{dw:?}");
    assert!(!dw.contains(&ro_nested.to_str().unwrap()), "{dw:?}");
    assert!(!dw.contains(&dw_under_dr.to_str().unwrap()), "{dw:?}");

    // policy.deny also collapses covered descendants (same/wildcard tool) while keeping the
    // covering real ancestor directory so Codex never re-injects collapsed descendants.
    assert!(spec.policy.deny.iter().any(
        |r| matches!(&r.scope, RuleScope::Path(p) if p.as_str() == dot_gemini.to_str().unwrap())
    ));
    assert!(!spec.policy.deny.iter().any(
        |r| matches!(&r.scope, RuleScope::Path(p) if p.as_str() == agy_token.to_str().unwrap())
    ));

    // Codex plan_session emits only top-level masks, never descendant mounts under masked dirs
    // (including when ctx.config_dir itself is denied as a whole directory).
    let mut ctx = fx.codex_ctx();
    ctx.config_dir =
        Some(org_agent_runtime::SpecPath::try_from(dot_codex.to_str().unwrap()).unwrap());
    let (launch, _) = codex.plan_session(&spec, &ctx).unwrap();
    let fs_arg = launch
        .args
        .iter()
        .find(|a| a.starts_with("permissions.office.filesystem="))
        .expect("office filesystem profile arg");
    assert!(fs_arg.contains(&format!("\"{}\"=\"none\"", dot_gemini.display())));
    assert!(!fs_arg.contains("antigravity-oauth-token"));
    assert!(!fs_arg.contains("auth.json"));
    assert!(!fs_arg.contains("git-credentials"));
    assert!(!fs_arg.contains("settings.json"));
    assert!(fs_arg.contains(&format!("\"{}\"=\"none\"", sibling_secret.display())));
    assert!(fs_arg.contains(&format!("\"{}\"=\"read\"", ro_dir.display())));
    assert!(!fs_arg.contains("sub/hooks"));
}

#[test]
fn task333_95_codex_unix_socket_network_flag_and_privileged_runtime_socket_masks() {
    let fx = CodexBwrapFixture::new();
    let codex = org_agent_runtime_codex::CodexRuntime::new();
    let sock = SpecPath::try_from("/office/run/o/own/s.sock").unwrap();

    // 1. With an allowed office socket, Codex enables `dangerously_allow_all_unix_sockets=true`
    //    iff the target lacks per-path AF_UNIX filtering (Linux), and keeps macOS unchanged.
    let mut with_sock = fx.spec(
        "codex",
        true,
        PermissionMode::AcceptEdits,
        vec![cap_any(ToolCapability::Shell)],
        Vec::new(),
    );
    with_sock.sandbox.allowed_unix_sockets = vec![sock.clone()];
    let (launch_with, _) = codex.plan_session(&with_sock, &fx.codex_ctx()).unwrap();
    let net_with = launch_with
        .args
        .iter()
        .find(|a| a.starts_with("permissions.office.network="))
        .expect("network profile arg");
    assert!(net_with.contains("unix_sockets={\"/office/run/o/own/s.sock\"=\"allow\"}"));
    assert_eq!(
        net_with.contains("dangerously_allow_all_unix_sockets=true"),
        !org_platform::confinement::unix_socket_path_filter_supported(),
        "{net_with}"
    );

    // 2. Without any allowed_unix_sockets, `dangerously_allow_all_unix_sockets` is NEVER set.
    let mut no_sock = fx.spec(
        "codex",
        true,
        PermissionMode::AcceptEdits,
        vec![cap_any(ToolCapability::Shell)],
        Vec::new(),
    );
    no_sock.sandbox.allowed_unix_sockets.clear();
    let (launch_none, _) = codex.plan_session(&no_sock, &fx.codex_ctx()).unwrap();
    let net_none = launch_none
        .args
        .iter()
        .find(|a| a.starts_with("permissions.office.network="))
        .expect("network profile arg");
    assert!(!net_none.contains("dangerously_allow_all_unix_sockets"));

    // 3. `SessionManager` denies sibling office sockets under `<run>/o/<other>` (keeping own
    //    socket reachable) and `/run/user/<effective_uid>` privileged sockets even without
    //    relying on `XDG_RUNTIME_DIR`.
    let run_dir = tempfile::tempdir().unwrap();
    let own_dir = run_dir.path().join("o/3f02b2013fa2");
    let other_dir = run_dir.path().join("o/4f02b2013fa3");
    let outside_dir = run_dir.path().join("outside-sibling");
    fs::create_dir_all(&own_dir).unwrap();
    fs::create_dir_all(&other_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();
    // Leaf symlinks inside `<run>/o/` must never be followed into own socket dir or `/`, while
    // a symlink pointing to an unrelated sibling is masked at its unresolved link path only.
    let link_to_own = run_dir.path().join("o/aaaa1111aaaa");
    let link_to_root = run_dir.path().join("o/bbbb2222bbbb");
    let link_to_outside = run_dir.path().join("o/cccc3333cccc");
    org_platform::fs::create_symlink(&own_dir, &link_to_own).unwrap();
    org_platform::fs::create_symlink(std::path::Path::new("/"), &link_to_root).unwrap();
    org_platform::fs::create_symlink(&outside_dir, &link_to_outside).unwrap();
    let own_sock = own_dir.join("s.sock");
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let cfg = SessionManagerConfig::with_runtimes(own_sock.clone(), RuntimeRegistry::production());
    let mgr = SessionManager::new(office, cfg);
    let denies = mgr.denied_office_globs_for(None);
    let deny_strs: Vec<&str> = denies.iter().map(PathPattern::as_str).collect();
    let other_canon = other_dir.canonicalize().unwrap();
    let own_canon = own_dir.canonicalize().unwrap();
    let outside_canon = outside_dir.canonicalize().unwrap();
    let link_outside_expected = run_dir
        .path()
        .join("o")
        .canonicalize()
        .unwrap()
        .join("cccc3333cccc");
    assert!(
        deny_strs
            .iter()
            .any(|p| p.starts_with(&other_canon.display().to_string())),
        "sibling office socket dir must be denied: {deny_strs:?}"
    );
    assert!(
        !deny_strs
            .iter()
            .any(|p| p.starts_with(&own_canon.display().to_string())),
        "own office socket dir must remain reachable even with symlink pointing to it: {deny_strs:?}"
    );
    assert!(
        !deny_strs.contains(&"/"),
        "symlink targeting `/` inside `<run>/o/` must never emit `/` deny: {deny_strs:?}"
    );
    assert!(
        deny_strs.contains(&link_outside_expected.to_str().unwrap()),
        "outside symlink in `<run>/o/` must be masked at unresolved link path: {deny_strs:?}"
    );
    assert!(
        !deny_strs
            .iter()
            .any(|p| p.starts_with(&outside_canon.display().to_string())),
        "outside symlink in `<run>/o/` must not be dereferenced into target: {deny_strs:?}"
    );
    if let Ok(uid) = org_platform::fs::effective_uid() {
        for expected in [
            format!("/run/user/{uid}/bus"),
            format!("/run/user/{uid}/openssh_agent"),
            format!("/run/user/{uid}/systemd/**"),
            format!("/run/user/{uid}/gnupg/**"),
            format!("/run/user/{uid}/dbus-1/**"),
        ] {
            assert!(
                deny_strs.contains(&expected.as_str()),
                "missing privileged user-runtime socket deny `{expected}`: {deny_strs:?}"
            );
        }
        let user_root = format!("/run/user/{uid}");
        let user_root_glob = format!("/run/user/{uid}/**");
        assert!(
            !deny_strs.contains(&user_root.as_str())
                && !deny_strs.contains(&user_root_glob.as_str()),
            "must never blanket-deny `/run/user/{uid}` itself: {deny_strs:?}"
        );
    }
}
