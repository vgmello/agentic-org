//! Unit tests for manager helpers (instructions, binding files, bwrap pruning, Rust caches).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use org_agent_runtime::{
    AgentIdentity, AgentName, LaunchContext, PathPattern, RuntimeId, SessionId, SessionKind,
    SessionSpec, SpecPath,
};
use org_office::organization_family::records::PermissionPreset;
use org_supervise::{Environment, SearchPath};

use crate::binding::RunBindingRegistry;
use crate::preset::{apply_worktree_sandbox_rules, build_session_policy};

use super::environment::{
    agent_git_identity, combine_agent_instructions, office_env_names, write_owner_only_binding_file,
};
use super::rust_toolchain::{
    append_rust_toolchain_env, link_host_rust_caches, RustToolchainEnvInput,
};
use super::sandbox_rules::{
    append_runtime_credential_denies, append_runtime_credential_denies_for_home,
    collect_agy_read_only_dirs,
};
use super::sandbox_runner::{
    apply_linux_claude_bwrap_pruning_for_test as apply_linux_claude_bwrap_pruning,
    pattern_exists_for_bwrap,
};
use super::BindingGuard;
use std::os::unix::fs::PermissionsExt as _;

#[test]
fn combine_agent_instructions_merges_and_deduplicates_cleanly() {
    assert_eq!(combine_agent_instructions("", None), "");
    assert_eq!(
        combine_agent_instructions("  role body  ", None),
        "role body"
    );
    assert_eq!(
        combine_agent_instructions("", Some("  exec prompt  ")),
        "exec prompt"
    );
    assert_eq!(
        combine_agent_instructions("same text", Some("same text")),
        "same text"
    );
    assert_eq!(
        combine_agent_instructions("profile", Some("exec")),
        "exec\n\nprofile"
    );
}

#[test]
fn binding_file_is_owner_only_and_removed_on_guard_drop() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("session-binding-run-1.v1");
    let bindings = RunBindingRegistry::new();
    let issued = bindings.issue("emp-1", "run-1", "sess-1", 0, None).unwrap();
    {
        let _guard = BindingGuard::new(&bindings, "emp-1", "run-1", &file);
        write_owner_only_binding_file(&file, issued.expose_token()).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            issued.expose_token()
        );
    }
    assert!(!file.exists(), "BindingGuard drop must unlink binding file");
}

#[test]
fn prune_nonexistent_bwrap_denies_drops_absent_paths_and_preserves_policy_enforcement() {
    use crate::preset::{decide_escalation_with_roots, EscalationDisposition};
    use org_agent_runtime::{
        AgentRuntime, ApprovalId, ApprovalKind, ApprovalRequest, Escalation, ToolCapability,
    };

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let workspace = root.join("workspace");
    let existing_db = root.join("office.db");
    let existing_dir = root.join("objects").join("info");
    let existing_sibling = root.join("agents").join("sibling-live");
    let absent_journal = root.join("office.db-journal");
    let absent_sibling = root.join("agents").join("sibling-1");
    let absent_hooks = root.join("repo.git").join("hooks");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&existing_dir).unwrap();
    std::fs::create_dir_all(existing_sibling.join("home")).unwrap();
    std::fs::write(&existing_db, b"sqlite").unwrap();
    // Plant a symlink inside an existing sibling agent's home pointing to a shared host path
    // (`TASK-163`): Linux bwrap denyRead must mask `sibling-live` at its directory boundary
    // without `/**` traversal so bwrap never follows the symlink onto host `.rustup`/`.cargo`.
    let fake_host_rustup = root.join("host-rustup");
    std::fs::create_dir_all(&fake_host_rustup).unwrap();
    org_platform::fs::create_symlink(&fake_host_rustup, &existing_sibling.join("home/.rustup"))
        .unwrap();

    let denied = vec![
        PathPattern::try_from(existing_db.to_str().unwrap()).unwrap(),
        PathPattern::try_from(format!("{}/**", existing_dir.display()).as_str()).unwrap(),
        PathPattern::try_from(format!("{}/**", existing_sibling.display()).as_str()).unwrap(),
        PathPattern::try_from(absent_journal.to_str().unwrap()).unwrap(),
        PathPattern::try_from(format!("{}/**", absent_sibling.display()).as_str()).unwrap(),
        PathPattern::try_from("/run/user/*/bus").unwrap(),
    ];
    let ws_spec = SpecPath::try_from(workspace.to_str().unwrap()).unwrap();
    let mut preset_cfg = build_session_policy(
        PermissionPreset::AutonomousSandboxed,
        true,
        &ws_spec,
        None,
        &denied,
        1,
    )
    .unwrap();
    let absent_hooks_pat =
        PathPattern::try_from(format!("{}/**", absent_hooks.display()).as_str()).unwrap();
    apply_worktree_sandbox_rules(&mut preset_cfg, &[], &[absent_hooks_pat]);

    // Exercise `apply_linux_claude_bwrap_pruning` directly with `AcceptEdits` and a non-empty
    // allow rule so we verify absent-path pruning clears `spec.policy.allow` and downgrades
    // `AcceptEdits -> Ask`, while `preset_cfg.policy` stays 100% intact for
    // `decide_escalation_with_roots`.
    let mut spec_policy = preset_cfg.policy.clone();
    spec_policy.allow.push(org_agent_runtime::Rule {
        tool: org_agent_runtime::RuleTool::try_from("Read").unwrap(),
        scope: org_agent_runtime::RuleScope::Any,
    });
    let mut spec = SessionSpec {
        runtime: RuntimeId::try_from("claude").unwrap(),
        kind: SessionKind::Home {},
        agent: AgentIdentity {
            name: AgentName::try_from("eng").unwrap(),
            description: "Engineer".to_owned(),
            prompt: "Engineer".to_owned(),
        },
        model: None,
        effort: None,
        workspace: ws_spec,
        read_only_dirs: Vec::new(),
        instructions: String::new(),
        repository_instructions: String::new(),
        permission_mode: org_agent_runtime::PermissionMode::AcceptEdits,
        policy: spec_policy,
        sandbox: preset_cfg.sandbox.clone(),
        mcp_servers: Default::default(),
        tools: preset_cfg.allowed_tools.clone(),
        operator_shell_prefixes: Vec::new(),
    };
    apply_linux_claude_bwrap_pruning(&mut spec);
    assert_eq!(spec.permission_mode, org_agent_runtime::PermissionMode::Ask);
    assert!(spec.policy.allow.is_empty());

    let deny_read: Vec<&str> = spec
        .sandbox
        .deny_read
        .iter()
        .map(PathPattern::as_str)
        .collect();
    let deny_write: Vec<&str> = spec
        .sandbox
        .deny_write
        .iter()
        .map(PathPattern::as_str)
        .collect();
    assert!(deny_read.contains(&existing_db.to_str().unwrap()));
    // Concrete existing directory globs normalize to directory paths without trailing `/**`
    // so Linux `bwrap` masks them atomically without traversing symlinks (`TASK-163`).
    assert!(deny_read.contains(&existing_dir.to_str().unwrap()));
    assert!(!deny_read.iter().any(|p| p.ends_with("objects/info/**")));
    assert!(deny_read.contains(&existing_sibling.to_str().unwrap()));
    assert!(!deny_read.iter().any(|p| p.ends_with("sibling-live/**")));
    assert!(deny_read.contains(&"/run/user/*/bus"));
    assert!(!deny_read.contains(&absent_journal.to_str().unwrap()));
    assert!(!deny_read.iter().any(|p| p.contains("sibling-1")));
    assert!(!deny_write.iter().any(|p| p.contains("repo.git/hooks")));
    assert!(!deny_write.iter().any(|p| p.contains(".git/hooks")));
    let runtime_dir = root.join("rt");
    let tmpdir = root.join("tmp");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&tmpdir).unwrap();
    let ctx = LaunchContext {
        runtime_path: PathBuf::from("/usr/local/bin/claude"),
        runtime_version: None,
        runtime_dir: SpecPath::try_from(runtime_dir.to_str().unwrap()).unwrap(),
        tmpdir: SpecPath::try_from(tmpdir.to_str().unwrap()).unwrap(),
        office_env_names: office_env_names(),
        new_session_id: Some(SessionId::try_from("11111111-1111-4111-8111-111111111111").unwrap()),
        resume: None,
        config_dir: None,
    };
    let (plan, _) = org_agent_runtime_claude::ClaudeRuntime::new()
        .plan_session(&spec, &ctx)
        .unwrap();
    let settings_bytes = &plan
        .files
        .iter()
        .find(|f| f.rel_path.as_str() == "claude-settings.json")
        .unwrap()
        .contents;
    let settings: serde_json::Value = serde_json::from_slice(settings_bytes).unwrap();
    let perm_denies: Vec<&str> = settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert!(perm_denies.contains(&format!("Read(/{})", existing_db.display()).as_str()));
    assert!(!perm_denies.contains(&format!("Read(/{})", absent_journal.display()).as_str()));
    assert!(!perm_denies.contains(&format!("Read(/{}/**)", absent_sibling.display()).as_str()));
    assert!(!perm_denies.contains(&format!("Write(/{}/**)", absent_hooks.display()).as_str()));
    assert_eq!(settings["permissions"]["allow"], serde_json::json!([]));
    assert!(
        plan.args
            .windows(2)
            .any(|w| w == ["--permission-mode", "manual"]),
        "pruned Linux Claude spec must stay pinned to --permission-mode manual: {:?}",
        plan.args
    );

    let mut write_req = ApprovalRequest::new(
        ApprovalId::new("req-absent-sibling"),
        ApprovalKind::FileChange,
        Escalation::None,
        "Write",
        serde_json::json!({
            "file_path": format!("{}/secret.txt", absent_sibling.display())
        }),
    );
    write_req.capability = Some(ToolCapability::Edit);
    assert!(matches!(
        decide_escalation_with_roots(
            &write_req,
            &preset_cfg.policy,
            preset_cfg.preset,
            None,
            Some(&preset_cfg.sandbox.writable_roots),
        ),
        EscalationDisposition::AutoDeny { .. }
    ));
}

fn set_owner_only(p: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn cargo_net_offline_and_zero_copy_rust_cache_symlinks_never_expose_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cargo_dir = root.join("host-cargo");
    let rustup_dir = root.join("host-rustup");
    let helper_dir = root.join("helpers");
    let agent_base = root.join("agent-1");
    let home_dir = agent_base.join("home");
    let ws_dir = root.join("ws");
    for d in [
        &cargo_dir,
        &cargo_dir.join("registry/index"),
        &cargo_dir.join("registry/cache"),
        &cargo_dir.join("git/db"),
        &rustup_dir,
        &helper_dir,
        &agent_base,
        &home_dir,
        &ws_dir,
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    set_owner_only(&agent_base);
    set_owner_only(&home_dir);
    std::fs::write(cargo_dir.join("credentials"), b"secret-1").unwrap();
    std::fs::write(cargo_dir.join("credentials.toml"), b"secret-2").unwrap();
    std::fs::write(cargo_dir.join("config.toml"), b"host-config").unwrap();
    let search = SearchPath::new(
        &helper_dir,
        std::ffi::OsStr::new("/usr/bin"),
        &[home_dir.clone(), ws_dir.clone()],
    )
    .unwrap();

    let mut sandboxed = Vec::new();
    append_rust_toolchain_env(
        &mut sandboxed,
        RustToolchainEnvInput {
            agent_home: Some(&home_dir),
            agent_base: Some(&agent_base),
            rustup_explicit: Some(rustup_dir.as_os_str().to_os_string()),
            cargo_explicit: Some(cargo_dir.as_os_str().to_os_string()),
            host_home: None,
            forbidden: &[home_dir.clone(), ws_dir.clone()],
            sandbox_enabled: true,
        },
    );
    assert!(sandboxed
        .iter()
        .any(|(k, v)| k == "CARGO_NET_OFFLINE" && v == "true"));
    assert!(sandboxed
        .iter()
        .any(|(k, v)| k == "CARGO_HOME" && v == home_dir.join(".cargo").as_os_str()));
    assert!(sandboxed.iter().any(|(k, v)| {
        k == "CARGO_TARGET_DIR" && v == agent_base.join("cache/cargo-target").as_os_str()
    }));
    assert!(sandboxed
        .iter()
        .any(|(k, v)| k == "CARGO_INCREMENTAL" && v == "0"));
    assert!(sandboxed
        .iter()
        .any(|(k, v)| k == "RUSTUP_HOME" && v == rustup_dir.as_os_str()));
    assert!(Environment::new(search, &sandboxed).is_ok());

    // Split read-only/writable Cargo layout (`TASK-135`): `registry/{index,cache}` and `git/db`
    // point read-only to host caches while `registry/src`, `git/checkouts`, and `cache/cargo-target`
    // are real owner-only per-agent writable dirs. Credentials, config, and `.rustup` are NEVER linked.
    assert!(home_dir
        .join(".cargo/registry")
        .symlink_metadata()
        .unwrap()
        .is_dir());
    assert_eq!(
        std::fs::read_link(home_dir.join(".cargo/registry/index")).unwrap(),
        cargo_dir.join("registry/index")
    );
    assert_eq!(
        std::fs::read_link(home_dir.join(".cargo/registry/cache")).unwrap(),
        cargo_dir.join("registry/cache")
    );
    assert!(home_dir
        .join(".cargo/registry/src")
        .symlink_metadata()
        .unwrap()
        .is_dir());
    assert!(home_dir
        .join(".cargo/git")
        .symlink_metadata()
        .unwrap()
        .is_dir());
    assert_eq!(
        std::fs::read_link(home_dir.join(".cargo/git/db")).unwrap(),
        cargo_dir.join("git/db")
    );
    assert!(home_dir
        .join(".cargo/git/checkouts")
        .symlink_metadata()
        .unwrap()
        .is_dir());
    assert_eq!(
        std::fs::metadata(agent_base.join("cache/cargo-target"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    for absent in [
        ".rustup",
        ".cargo/credentials",
        ".cargo/credentials.toml",
        ".cargo/config.toml",
    ] {
        assert!(!home_dir.join(absent).exists(), "{absent} must never exist");
    }

    // Legacy `<agent_home>/.rustup` and `<agent_home>/.cargo/registry` symlinks migrate cleanly.
    org_platform::fs::create_symlink(&rustup_dir, &home_dir.join(".rustup")).unwrap();
    std::fs::remove_dir_all(home_dir.join(".cargo/registry")).unwrap();
    org_platform::fs::create_symlink(
        &cargo_dir.join("registry"),
        &home_dir.join(".cargo/registry"),
    )
    .unwrap();
    assert!(link_host_rust_caches(
        &home_dir,
        Some(&rustup_dir),
        Some(&cargo_dir),
        &[home_dir.clone(), ws_dir.clone()],
    )
    .is_some());
    assert!(home_dir.join(".rustup").symlink_metadata().is_err());
    assert!(home_dir
        .join(".cargo/registry")
        .symlink_metadata()
        .unwrap()
        .is_dir());

    let mut unsandboxed = Vec::new();
    append_rust_toolchain_env(
        &mut unsandboxed,
        RustToolchainEnvInput {
            agent_home: None,
            agent_base: None,
            rustup_explicit: None,
            cargo_explicit: Some(cargo_dir.as_os_str().to_os_string()),
            host_home: None,
            forbidden: &[home_dir, ws_dir],
            sandbox_enabled: false,
        },
    );
    assert!(!unsandboxed.iter().any(|(k, _)| k == "CARGO_NET_OFFLINE"));
}

#[test]
fn rust_cache_tamper_widened_mode_and_symlink_hardening_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cargo_dir = root.join("host-cargo");
    let rustup_dir = root.join("host-rustup");
    let ws_dir = root.join("ws");
    let home_dir = root.join("ok-home");
    for d in [
        &cargo_dir.join("registry/index"),
        &cargo_dir.join("git/db"),
        &rustup_dir,
        &ws_dir,
        &home_dir,
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    set_owner_only(&home_dir);

    // B1: symlinked `<agent_home>/.cargo` must be refused without planting symlinks outside home.
    let escape_target = root.join("external-target");
    let tampered_home = root.join("tampered-home");
    std::fs::create_dir_all(&escape_target).unwrap();
    std::fs::create_dir_all(&tampered_home).unwrap();
    set_owner_only(&tampered_home);
    org_platform::fs::create_symlink(&escape_target, &tampered_home.join(".cargo")).unwrap();
    let mut tampered_env = Vec::new();
    append_rust_toolchain_env(
        &mut tampered_env,
        RustToolchainEnvInput {
            agent_home: Some(&tampered_home),
            agent_base: None,
            rustup_explicit: Some(rustup_dir.as_os_str().to_os_string()),
            cargo_explicit: Some(cargo_dir.as_os_str().to_os_string()),
            host_home: None,
            forbidden: &[tampered_home.clone(), ws_dir.clone()],
            sandbox_enabled: true,
        },
    );
    assert!(!escape_target.join("registry").exists());
    assert!(!tampered_env.iter().any(|(k, _)| k == "CARGO_HOME"));
    assert!(tampered_env
        .iter()
        .any(|(k, v)| k == "CARGO_NET_OFFLINE" && v == "true"));

    // B1: regular file at `<agent_home>/.cargo/registry` and `git` fails closed.
    let file_home = root.join("file-home");
    std::fs::create_dir_all(file_home.join(".cargo")).unwrap();
    set_owner_only(&file_home);
    set_owner_only(&file_home.join(".cargo"));
    std::fs::write(file_home.join(".cargo").join("registry"), b"not-a-dir").unwrap();
    std::fs::write(file_home.join(".cargo").join("git"), b"not-a-dir").unwrap();
    assert!(link_host_rust_caches(
        &file_home,
        None,
        Some(&cargo_dir),
        &[file_home.clone(), ws_dir.clone()],
    )
    .is_none());

    // Widened `.cargo` (0755) is tightened back to 0700 through its descriptor and linked.
    let wide_cargo_home = root.join("wide-cargo-home");
    std::fs::create_dir_all(wide_cargo_home.join(".cargo")).unwrap();
    set_owner_only(&wide_cargo_home);
    std::fs::set_permissions(
        wide_cargo_home.join(".cargo"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert!(link_host_rust_caches(
        &wide_cargo_home,
        None,
        Some(&cargo_dir),
        &[wide_cargo_home.clone(), ws_dir.clone()],
    )
    .is_some());
    assert_eq!(
        std::fs::metadata(wide_cargo_home.join(".cargo"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o700
    );

    // Widened or symlinked agent home itself is refused before anything is created inside it.
    for (label, refused_home) in [
        ("widened-mode", root.join("wide-home")),
        ("symlinked-home", root.join("link-home")),
    ] {
        if label == "widened-mode" {
            std::fs::create_dir_all(&refused_home).unwrap();
            std::fs::set_permissions(&refused_home, std::fs::Permissions::from_mode(0o755))
                .unwrap();
        } else {
            org_platform::fs::create_symlink(&home_dir, &refused_home).unwrap();
        }
        let mut refused_env = Vec::new();
        append_rust_toolchain_env(
            &mut refused_env,
            RustToolchainEnvInput {
                agent_home: Some(&refused_home),
                agent_base: None,
                rustup_explicit: None,
                cargo_explicit: Some(cargo_dir.as_os_str().to_os_string()),
                host_home: None,
                forbidden: &[refused_home.clone(), ws_dir.clone()],
                sandbox_enabled: true,
            },
        );
        assert!(
            !refused_env.iter().any(|(k, _)| k == "CARGO_HOME"),
            "{label}: no CARGO_HOME for a refused home: {refused_env:?}"
        );
    }
    assert!(!root.join("wide-home").join(".cargo").exists());
}

#[test]
fn pattern_exists_for_bwrap_preserves_root_glob_and_agy_credential_denies_match_adapter() {
    assert!(pattern_exists_for_bwrap(
        &PathPattern::try_from("/**").unwrap()
    ));
    assert!(pattern_exists_for_bwrap(
        &PathPattern::try_from("/*").unwrap()
    ));
    let mut agy_denies = Vec::new();
    append_runtime_credential_denies(
        &crate::runtime_registry::RuntimeRegistry::production(),
        None,
        &mut agy_denies,
    );
    if std::env::var_os("HOME").is_some() {
        for rel in org_agent_runtime_acp::AGY_CONFIG_CREDENTIAL_FILES {
            assert!(
                agy_denies.iter().any(|p| p.as_str().ends_with(rel)),
                "missing agy credential deny for `{rel}`: {agy_denies:?}"
            );
        }
        for rel in org_agent_runtime_acp::GEMINI_HOST_CREDENTIAL_FILES
            .iter()
            .chain(org_agent_runtime_acp::KIMI_HOST_CREDENTIAL_FILES)
            .chain(org_agent_runtime_acp::PI_HOST_CREDENTIAL_FILES)
        {
            assert!(
                agy_denies.iter().any(|p| p.as_str().ends_with(rel)),
                "missing ACP runtime credential deny for `{rel}`: {agy_denies:?}"
            );
        }
    }
}

#[test]
fn agy_read_only_dirs_mounts_release_store_and_toolchain_subdirs_never_cargo_root() {
    use org_agent_runtime::AgentRuntime as _;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let release_bin = root.join("release-store/releases/0.1.0-v14");
    let shim_bin = root.join("bin");
    let rustup_dir = root.join("host-rustup");
    let cargo_dir = root.join("host-cargo");
    let bun_dir = root.join("host-bun");
    let home_dir = root.join("agent-home");
    let ws_dir = root.join("workspace");
    let wt_dir = root.join("agent-worktree");
    let target_dir = root.join("cargo-target");
    let rt_dir = root.join("runtime");
    let tmp_dir = root.join("tmp");
    for d in [
        &release_bin,
        &shim_bin,
        &rustup_dir,
        &cargo_dir.join("bin"),
        &cargo_dir.join("registry"),
        &cargo_dir.join("git"),
        &bun_dir.join("bin"),
        &bun_dir.join("install/cache"),
        &home_dir,
        &ws_dir,
        &wt_dir,
        &target_dir,
        &rt_dir,
        &tmp_dir,
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(release_bin.join("agent-os"), b"#!/bin/sh\n").unwrap();
    org_platform::fs::create_symlink(&release_bin.join("agent-os"), &shim_bin.join("agent-os"))
        .unwrap();
    std::fs::write(cargo_dir.join("credentials.toml"), b"secret").unwrap();

    let forbidden = vec![home_dir.clone(), ws_dir.clone()];
    let ro_dirs = collect_agy_read_only_dirs(
        &shim_bin,
        None,
        Some(rustup_dir.as_os_str().to_os_string()),
        Some(cargo_dir.as_os_str().to_os_string()),
        Some(bun_dir.as_os_str().to_os_string()),
        None,
        &forbidden,
    );
    let ro_strs: Vec<&str> = ro_dirs.iter().map(SpecPath::as_str).collect();
    assert!(ro_strs.contains(&shim_bin.to_str().unwrap()));
    assert!(ro_strs.contains(&release_bin.to_str().unwrap()));
    assert!(ro_strs.contains(&rustup_dir.to_str().unwrap()));
    assert!(ro_strs.contains(&cargo_dir.join("bin").to_str().unwrap()));
    assert!(ro_strs.contains(&cargo_dir.join("registry").to_str().unwrap()));
    assert!(ro_strs.contains(&cargo_dir.join("git").to_str().unwrap()));
    assert!(ro_strs.contains(&bun_dir.join("bin").to_str().unwrap()));
    assert!(ro_strs.contains(&bun_dir.join("install/cache").to_str().unwrap()));
    assert!(
        !ro_strs.contains(&cargo_dir.to_str().unwrap()),
        "must NEVER mount raw host CARGO_HOME root into Agy sandbox: {ro_strs:?}"
    );
    assert!(
        !ro_strs.contains(&bun_dir.to_str().unwrap()),
        "must NEVER mount raw host BUN_INSTALL root into Agy sandbox: {ro_strs:?}"
    );
    assert!(!ro_strs.contains(&"/"));

    // Ancestors of forbidden dirs (`root` contains `home_dir`/`ws_dir`), raw `$HOME`,
    // symlinked `CARGO_HOME/bin -> CARGO_HOME`, and any symlink escaping `BUN_INSTALL` (`bin`,
    // `install`, or `install/cache` pointing sideways or upward) MUST all be refused (`TASK-164`).
    let symlink_cargo = root.join("symlink-cargo");
    std::fs::create_dir_all(&symlink_cargo).unwrap();
    org_platform::fs::create_symlink(&symlink_cargo, &symlink_cargo.join("bin")).unwrap();
    let secret_dir = root.join("host-secrets");
    std::fs::create_dir_all(&secret_dir).unwrap();
    let bun_sideways = root.join("bun-sideways");
    std::fs::create_dir_all(bun_sideways.join("install")).unwrap();
    org_platform::fs::create_symlink(&secret_dir, &bun_sideways.join("bin")).unwrap();
    org_platform::fs::create_symlink(&secret_dir, &bun_sideways.join("install/cache")).unwrap();
    let bun_upward = root.join("bun-upward");
    std::fs::create_dir_all(bun_upward.join("install")).unwrap();
    org_platform::fs::create_symlink(
        &bun_upward.join("install"),
        &bun_upward.join("install/cache"),
    )
    .unwrap();
    let bun_install_link = root.join("bun-install-link");
    std::fs::create_dir_all(&bun_install_link).unwrap();
    std::fs::create_dir_all(secret_dir.join("cache")).unwrap();
    org_platform::fs::create_symlink(&secret_dir, &bun_install_link.join("install")).unwrap();
    for hostile_bun in [
        &symlink_cargo,
        &bun_sideways,
        &bun_upward,
        &bun_install_link,
    ] {
        let hostile_ro = collect_agy_read_only_dirs(
            &root,
            None,
            Some(root.as_os_str().to_os_string()),
            Some(symlink_cargo.as_os_str().to_os_string()),
            Some(hostile_bun.as_os_str().to_os_string()),
            Some(root.as_os_str().to_os_string()),
            &forbidden,
        );
        assert!(
            hostile_ro.is_empty(),
            "hostile mounts for `{}` must be refused: {hostile_ro:?}",
            hostile_bun.display()
        );
    }

    // Verify `AgyRuntime::plan_session` emits `--add-dir` for every collected RO dir AND every
    // granted writable root (worktrees, CARGO_TARGET_DIR) beyond `workspace`.
    let ws_spec = SpecPath::try_from(ws_dir.to_str().unwrap()).unwrap();
    let mut preset_cfg = build_session_policy(
        PermissionPreset::AutonomousSandboxed,
        true,
        &ws_spec,
        None,
        &[],
        1,
    )
    .unwrap();
    preset_cfg
        .sandbox
        .writable_roots
        .push(SpecPath::try_from(wt_dir.to_str().unwrap()).unwrap());
    preset_cfg
        .sandbox
        .writable_roots
        .push(SpecPath::try_from(target_dir.to_str().unwrap()).unwrap());
    let spec = SessionSpec {
        runtime: RuntimeId::try_from("agy").unwrap(),
        kind: SessionKind::Home {},
        agent: AgentIdentity {
            name: AgentName::try_from("worker-eu-agy").unwrap(),
            description: "Worker".to_owned(),
            prompt: "Worker".to_owned(),
        },
        model: None,
        effort: None,
        workspace: ws_spec,
        read_only_dirs: ro_dirs,
        instructions: String::new(),
        repository_instructions: String::new(),
        permission_mode: preset_cfg.permission_mode,
        policy: preset_cfg.policy,
        sandbox: preset_cfg.sandbox,
        mcp_servers: Default::default(),
        tools: preset_cfg.allowed_tools,
        operator_shell_prefixes: Vec::new(),
    };
    let ctx = LaunchContext {
        runtime_path: PathBuf::from("/usr/local/bin/agy"),
        runtime_version: None,
        runtime_dir: SpecPath::try_from(rt_dir.to_str().unwrap()).unwrap(),
        tmpdir: SpecPath::try_from(tmp_dir.to_str().unwrap()).unwrap(),
        office_env_names: office_env_names(),
        new_session_id: None,
        resume: None,
        config_dir: None,
    };
    let (plan, _) = org_agent_runtime_acp::AgyRuntime::new()
        .plan_session(&spec, &ctx)
        .unwrap();
    for expected in [
        release_bin.to_str().unwrap(),
        rustup_dir.to_str().unwrap(),
        cargo_dir.join("bin").to_str().unwrap(),
        cargo_dir.join("registry").to_str().unwrap(),
        bun_dir.join("bin").to_str().unwrap(),
        bun_dir.join("install/cache").to_str().unwrap(),
        wt_dir.to_str().unwrap(),
        target_dir.to_str().unwrap(),
    ] {
        assert!(
            plan.args.windows(2).any(|w| w == ["--add-dir", expected]),
            "Agy LaunchPlan missing --add-dir {expected}: {:?}",
            plan.args
        );
    }
    assert!(
        !plan
            .args
            .windows(2)
            .any(|w| w == ["--add-dir", cargo_dir.to_str().unwrap()]),
        "Agy LaunchPlan must NEVER emit --add-dir for host CARGO_HOME root: {:?}",
        plan.args
    );
}

#[test]
fn agent_git_identity_allows_plain_git_commit_without_global_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let helper_dir = root.join("helpers");
    let home_dir = root.join("home");
    let repo_dir = root.join("repo");
    for d in [&helper_dir, &home_dir, &repo_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (git_name, git_email) = agent_git_identity("Worker EU\nAgy", "Worker_EU.Agy");
    assert_eq!(git_name, "Worker EU Agy");
    assert_eq!(git_email, "worker_eu-agy@agents.agentic-org.local");
    assert_eq!(
        agent_git_identity("<>...", "Worker_EU.Agy").0,
        "worker_eu-agy"
    );

    let search = SearchPath::new(
        &helper_dir,
        std::ffi::OsStr::new("/usr/bin:/bin"),
        &[home_dir.clone(), repo_dir.clone()],
    )
    .unwrap();
    let git_context = [
        (OsString::from("GIT_AUTHOR_NAME"), OsString::from(&git_name)),
        (
            OsString::from("GIT_AUTHOR_EMAIL"),
            OsString::from(&git_email),
        ),
        (
            OsString::from("GIT_COMMITTER_NAME"),
            OsString::from(&git_name),
        ),
        (
            OsString::from("GIT_COMMITTER_EMAIL"),
            OsString::from(&git_email),
        ),
    ];
    let env = Environment::new(
        search,
        &[(OsString::from("HOME"), home_dir.as_os_str().to_os_string())],
    )
    .unwrap()
    .with_context(&git_context)
    .unwrap();
    let env_debug = format!("{env:?}");
    let names = office_env_names();
    for required in [
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
    ] {
        assert!(
            names.iter().any(|n| n.as_str() == required),
            "office_env_names missing {required}"
        );
        assert!(
            env_debug.contains(required),
            "Environment missing {required}: {env_debug}"
        );
    }

    // Run a real plain `git commit` with global & system gitconfigs disabled and zero `-c user.*`.
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo_dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(init.success());
    std::fs::write(repo_dir.join("hello.txt"), b"hi\n").unwrap();
    let add = std::process::Command::new("git")
        .args(["add", "hello.txt"])
        .current_dir(&repo_dir)
        .status()
        .unwrap();
    assert!(add.success());

    let mut commit_cmd = std::process::Command::new("git");
    commit_cmd
        .args(["commit", "-q", "-m", "plain commit"])
        .current_dir(&repo_dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home_dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    for (k, v) in &git_context {
        commit_cmd.env(k, v);
    }
    let commit_out = commit_cmd.output().unwrap();
    assert!(
        commit_out.status.success(),
        "plain git commit failed: {}",
        String::from_utf8_lossy(&commit_out.stderr)
    );
    let log = std::process::Command::new("git")
        .args(["log", "-1", "--format=%an|%ae|%cn|%ce"])
        .current_dir(&repo_dir)
        .output()
        .unwrap();
    assert!(log.status.success());
    assert_eq!(
        String::from_utf8_lossy(&log.stdout).trim(),
        format!("{git_name}|{git_email}|{git_name}|{git_email}")
    );
}

#[test]
fn rust_cache_and_env_dirs_refuse_ancestors_of_forbidden_roots_symmetrically() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let durable = root.join("host").join("durable");
    let cargo_dir = root.join("cargo");
    let registry = cargo_dir.join("registry");
    let agent_home = root.join("agent-home");
    std::fs::create_dir_all(&durable).unwrap();
    std::fs::create_dir_all(registry.join("office-inside")).unwrap();
    std::fs::create_dir_all(&agent_home).unwrap();
    std::fs::set_permissions(&agent_home, std::fs::Permissions::from_mode(0o700)).unwrap();

    // A host Rust dir that CONTAINS a forbidden root would expose it (rules §3.1).
    let forbidden = vec![durable.clone()];
    assert!(super::host_rust_dir_env_from(
        Some(root.join("host").into_os_string()),
        None,
        ".cargo",
        &forbidden,
    )
    .is_none());
    assert!(super::host_rust_dir_env_from(
        Some(durable.join("..").join("..").into_os_string()),
        None,
        ".cargo",
        &forbidden,
    )
    .is_none());
    // A sibling of the forbidden root is still accepted.
    assert_eq!(
        super::host_rust_dir_env_from(
            Some(cargo_dir.clone().into_os_string()),
            None,
            ".cargo",
            &forbidden
        )
        .map(PathBuf::from),
        Some(cargo_dir.clone())
    );

    // The same holds for the read-only cache links planted in the agent home.
    let forbidden = vec![agent_home.clone(), registry.join("office-inside")];
    assert!(link_host_rust_caches(&agent_home, None, Some(&cargo_dir), &forbidden).is_none());
    assert!(
        std::fs::symlink_metadata(agent_home.join(".cargo").join("registry")).is_err(),
        "a cache that contains a forbidden root must never be linked"
    );
    let forbidden = vec![agent_home.clone(), root.join("elsewhere")];
    assert!(link_host_rust_caches(&agent_home, None, Some(&cargo_dir), &forbidden).is_some());
}

#[test]
fn bwrap_pruned_claude_plan_has_no_double_globstar_and_no_concrete_sibling_globs() {
    use org_agent_runtime::{AgentRuntime, Rule, RuleScope, RuleTool, SandboxSpec};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let workspace = root.join("workspace");
    let sibling = root.join("agents").join("sibling-live");
    let hooks = workspace.join(".git").join("hooks");
    let runtime_dir = root.join("rt");
    let tmpdir = root.join("tmp");
    for d in [&workspace, &sibling, &hooks, &runtime_dir, &tmpdir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let pat = |p: String| PathPattern::try_from(p.as_str()).unwrap();
    let sp = |p: &Path| SpecPath::try_from(p.to_str().unwrap()).unwrap();
    let mut spec = SessionSpec {
        runtime: RuntimeId::try_from("claude").unwrap(),
        kind: SessionKind::Home {},
        agent: AgentIdentity {
            name: AgentName::try_from("eng").unwrap(),
            description: "Engineer".to_owned(),
            prompt: "Engineer".to_owned(),
        },
        model: None,
        effort: None,
        workspace: sp(&workspace),
        read_only_dirs: vec![sp(&sibling)],
        instructions: String::new(),
        repository_instructions: String::new(),
        permission_mode: org_agent_runtime::PermissionMode::Ask,
        policy: org_agent_runtime::PermissionPolicy {
            version: 1,
            allow: Vec::new(),
            deny: vec![Rule {
                tool: RuleTool::try_from("*").unwrap(),
                scope: RuleScope::Path(pat(format!("{}/**/**", sibling.display()))),
            }],
        },
        sandbox: SandboxSpec {
            enabled: true,
            writable_roots: vec![sp(&workspace)],
            deny_write: vec![
                pat(format!("{}/**/**", hooks.display())),
                pat(format!("{}/**", sibling.display())),
            ],
            deny_read: vec![
                pat(format!("{}/**", sibling.display())),
                pat(format!("{}/**/**", sibling.display())),
            ],
            allowed_unix_sockets: Vec::new(),
        },
        mcp_servers: Default::default(),
        tools: None,
        operator_shell_prefixes: Vec::new(),
    };
    let linux_bwrap = !org_platform::confinement::unix_socket_path_filter_supported();
    if linux_bwrap {
        apply_linux_claude_bwrap_pruning(&mut spec);
        let deny_write: Vec<&str> = spec
            .sandbox
            .deny_write
            .iter()
            .map(PathPattern::as_str)
            .collect();
        assert!(
            deny_write.contains(&hooks.to_str().unwrap()),
            "{deny_write:?}"
        );
        assert!(
            deny_write.contains(&sibling.to_str().unwrap()),
            "{deny_write:?}"
        );
    }
    let ctx = LaunchContext {
        runtime_path: PathBuf::from("/usr/local/bin/claude"),
        runtime_version: None,
        runtime_dir: sp(&runtime_dir),
        tmpdir: sp(&tmpdir),
        office_env_names: office_env_names(),
        new_session_id: Some(SessionId::try_from("11111111-1111-4111-8111-111111111111").unwrap()),
        resume: None,
        config_dir: None,
    };
    let (plan, _) = org_agent_runtime_claude::ClaudeRuntime::new()
        .plan_session(&spec, &ctx)
        .unwrap();
    let settings: serde_json::Value = serde_json::from_slice(
        &plan
            .files
            .iter()
            .find(|f| f.rel_path.as_str() == "claude-settings.json")
            .unwrap()
            .contents,
    )
    .unwrap();
    let mut emitted: Vec<String> = Vec::new();
    for list in [
        &settings["permissions"]["deny"],
        &settings["sandbox"]["filesystem"]["denyWrite"],
        &settings["sandbox"]["filesystem"]["denyRead"],
    ] {
        for entry in list
            .as_array()
            .unwrap()
            .iter()
            .filter_map(serde_json::Value::as_str)
        {
            let path = entry
                .split_once('(')
                .and_then(|(_, rest)| rest.strip_suffix(')'))
                .unwrap_or(entry);
            emitted.push(path.trim_start_matches('/').to_owned());
        }
    }
    for path in &emitted {
        assert!(
            !path.contains("/**/**"),
            "malformed `/**/**` emitted: {path}"
        );
    }
    if linux_bwrap {
        let sibling_rel = sibling.to_str().unwrap().trim_start_matches('/');
        let hooks_rel = hooks.to_str().unwrap().trim_start_matches('/');
        for path in &emitted {
            assert!(
                !path.starts_with(sibling_rel) || !path.ends_with("/**"),
                "sibling directory walked with `/**` on Linux bwrap: {path}"
            );
            assert!(
                !path.starts_with(hooks_rel) || !path.ends_with("/**"),
                "concrete denyWrite directory walked with `/**` on Linux bwrap: {path}"
            );
        }
        assert!(emitted.iter().any(|p| p == sibling_rel), "{emitted:?}");
        assert!(emitted.iter().any(|p| p == hooks_rel), "{emitted:?}");
    }
}

#[test]
fn an_operator_session_starts_with_no_rust_toolchain() {
    use std::sync::Arc;
    let office = Arc::new(org_office::Office::for_test(
        org_office::TestOffice::default(),
    ));
    let sock = tempfile::tempdir().unwrap();
    let mgr = super::SessionManager::new(
        Arc::clone(&office),
        super::SessionManagerConfig::production(sock.path().join("office.sock")),
    );
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let binding = tmp.path().join("binding");
    let captured = mgr.captured_env(&super::environment::SessionEnvInput {
        home: home.path(),
        agent_base: None,
        workspace: home.path(),
        tmpdir: tmp.path(),
        employee_id: "tess",
        employee_name: "Tess",
        employee_handle: "tess",
        session_id: "sess-1",
        token: "token",
        binding_file: &binding,
        sandbox_enabled: true,
        operator: true,
    });
    let names: Vec<String> = captured
        .iter()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["HOME", "TMPDIR", "LANG", "TERM"]);
    assert!(
        !home.path().join(".cargo").exists(),
        "no cache links in her home"
    );
}

struct CredentialDenyFixture {
    _dir: tempfile::TempDir,
    fake_home: PathBuf,
    workspace: PathBuf,
    rt_dir: PathBuf,
    tmp_dir: PathBuf,
    expected_strs: Vec<String>,
    preset_cfg: crate::preset::PresetConfig,
}

impl CredentialDenyFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let fake_home = root.join("host-home");
        let workspace = root.join("workspace");
        let rt_dir = root.join("runtime");
        let tmp_dir = root.join("tmp");
        for d in [
            fake_home.join(".claude"),
            fake_home.join(".codex"),
            fake_home.join(".gemini/antigravity-cli"),
            workspace.clone(),
            rt_dir.clone(),
            tmp_dir.clone(),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        let expected_creds = vec![
            fake_home.join(".claude/.credentials.json"),
            fake_home.join(".codex/auth.json"),
            fake_home.join(".gemini/antigravity-cli/antigravity-oauth-token"),
            fake_home.join(".gemini/oauth_creds.json"),
            fake_home.join(".gemini/google_accounts.json"),
        ];
        for cred in &expected_creds {
            std::fs::write(cred, b"secret-token").unwrap();
        }
        let expected_strs: Vec<String> = expected_creds
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        let runtimes = crate::runtime_registry::RuntimeRegistry::production();
        let mut cred_denies = Vec::new();
        append_runtime_credential_denies_for_home(&runtimes, &fake_home, None, &mut cred_denies);
        for expected in &expected_strs {
            assert!(
                cred_denies.iter().any(|p| p.as_str() == expected),
                "append_runtime_credential_denies_for_home missing `{expected}`: {cred_denies:?}"
            );
        }
        let ws_spec = SpecPath::try_from(workspace.to_str().unwrap()).unwrap();
        let preset_cfg = build_session_policy(
            PermissionPreset::AutonomousSandboxed,
            true,
            &ws_spec,
            None,
            &cred_denies,
            1,
        )
        .unwrap();
        Self {
            _dir: dir,
            fake_home,
            workspace,
            rt_dir,
            tmp_dir,
            expected_strs,
            preset_cfg,
        }
    }

    fn sp(path: &Path) -> SpecPath {
        SpecPath::try_from(path.to_str().unwrap()).unwrap()
    }

    fn make_spec(&self, runtime_id: &str) -> SessionSpec {
        SessionSpec {
            runtime: RuntimeId::try_from(runtime_id).unwrap(),
            kind: SessionKind::Home {},
            agent: AgentIdentity {
                name: AgentName::try_from("eng").unwrap(),
                description: "Engineer".to_owned(),
                prompt: "Engineer".to_owned(),
            },
            model: None,
            effort: None,
            workspace: Self::sp(&self.workspace),
            read_only_dirs: Vec::new(),
            instructions: String::new(),
            repository_instructions: String::new(),
            permission_mode: self.preset_cfg.permission_mode,
            policy: self.preset_cfg.policy.clone(),
            sandbox: self.preset_cfg.sandbox.clone(),
            mcp_servers: Default::default(),
            tools: self.preset_cfg.allowed_tools.clone(),
            operator_shell_prefixes: Vec::new(),
        }
    }

    fn launch_ctx(
        &self,
        bin: &str,
        new_session_id: Option<SessionId>,
        config_dir: Option<SpecPath>,
    ) -> LaunchContext {
        LaunchContext {
            runtime_path: PathBuf::from(bin),
            runtime_version: None,
            runtime_dir: Self::sp(&self.rt_dir),
            tmpdir: Self::sp(&self.tmp_dir),
            office_env_names: office_env_names(),
            new_session_id,
            resume: None,
            config_dir,
        }
    }
}

#[test]
fn mcp_resume_affinity_tracks_server_workdir_but_ignores_changing_host_masks() {
    use org_agent_runtime::{McpServer, McpServerName};
    use std::collections::BTreeMap;

    let fixture = CredentialDenyFixture::new();
    let mut spec = fixture.make_spec("codex");
    let name = McpServerName::try_from("language").unwrap();
    spec.mcp_servers.insert(
        name.clone(),
        McpServer {
            command: SpecPath::try_from("/usr/bin/language-server").unwrap(),
            args: vec!["--stdio".into()],
        },
    );
    let mut cwds = BTreeMap::from([(name.clone(), fixture.workspace.clone())]);
    let hash = super::spec::compute_launch_spec_hash(&spec, None, &cwds).unwrap();
    spec.sandbox
        .deny_read
        .push(PathPattern::try_from("/other-agent/**").unwrap());
    assert_eq!(
        super::spec::compute_launch_spec_hash(&spec, None, &cwds).unwrap(),
        hash
    );
    cwds.insert(name, fixture.workspace.join("another-task"));
    assert_ne!(
        super::spec::compute_launch_spec_hash(&spec, None, &cwds).unwrap(),
        hash
    );
}

#[test]
fn claude_sandbox_deny_read_blocks_cross_runtime_host_credentials() {
    use org_agent_runtime::AgentRuntime as _;

    let fx = CredentialDenyFixture::new();
    // Claude keeps `host_config_subdir: None` so host `~/.claude` plugins are never mounted.
    assert!(org_agent_runtime_claude::ClaudeRuntime::new()
        .host_profile()
        .host_config_subdir
        .is_none());

    let mut claude_spec = fx.make_spec("claude");
    apply_linux_claude_bwrap_pruning(&mut claude_spec);
    let sid = SessionId::try_from("11111111-1111-4111-8111-111111111111").unwrap();
    let claude_ctx = fx.launch_ctx("/usr/local/bin/claude", Some(sid), None);
    let (claude_plan, _) = org_agent_runtime_claude::ClaudeRuntime::new()
        .plan_session(&claude_spec, &claude_ctx)
        .unwrap();
    let settings: serde_json::Value = serde_json::from_slice(
        &claude_plan
            .files
            .iter()
            .find(|f| f.rel_path.as_str() == "claude-settings.json")
            .unwrap()
            .contents,
    )
    .unwrap();
    let claude_deny_read: Vec<&str> = settings["sandbox"]["filesystem"]["denyRead"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    for expected in &fx.expected_strs {
        let expected_path = Path::new(expected);
        assert!(
            claude_deny_read.iter().any(|entry| {
                let entry_path = Path::new(entry);
                expected_path == entry_path
                    || (expected_path.starts_with(entry_path)
                        && std::fs::symlink_metadata(entry_path)
                            .is_ok_and(|m| m.file_type().is_dir()))
            }),
            "Claude sandbox denyRead must cover `{expected}` directly or via a real ancestor dir: {claude_deny_read:?}"
        );
    }
}

#[test]
fn codex_sandbox_blocks_cross_runtime_host_credentials_with_and_without_host_auth() {
    use org_agent_runtime::AgentRuntime as _;

    let fx = CredentialDenyFixture::new();
    let codex_spec = fx.make_spec("codex");
    for codex_cfg in [
        None,
        Some(CredentialDenyFixture::sp(&fx.fake_home.join(".codex"))),
    ] {
        let codex_ctx = fx.launch_ctx("/usr/local/bin/codex", None, codex_cfg);
        let (codex_plan, _) = org_agent_runtime_codex::CodexRuntime::new()
            .plan_session(&codex_spec, &codex_ctx)
            .unwrap();
        let fs_override = codex_plan
            .args
            .iter()
            .find(|arg| arg.starts_with("permissions.office.filesystem="))
            .expect("Codex permissions.office.filesystem override");
        for expected in &fx.expected_strs {
            let entry = format!(
                "{}={}",
                serde_json::to_string(expected).unwrap(),
                "\"none\""
            );
            assert!(
                fs_override.contains(&entry),
                "Codex sandbox missing `{entry}` in `{fs_override}`"
            );
        }
    }
}

#[test]
fn agy_sandbox_and_policy_block_cross_runtime_host_credentials() {
    use crate::preset::{decide_escalation_with_roots, EscalationDisposition};
    use org_agent_runtime::{
        AgentRuntime as _, ApprovalId, ApprovalKind, ApprovalRequest, Escalation, ToolCapability,
    };

    let fx = CredentialDenyFixture::new();
    let agy_spec = fx.make_spec("agy");
    for expected in &fx.expected_strs {
        assert!(
            agy_spec
                .sandbox
                .deny_read
                .iter()
                .any(|p| p.as_str() == expected),
            "Agy spec.sandbox.deny_read missing `{expected}`"
        );
        let mut req = ApprovalRequest::new(
            ApprovalId::new("req-cred"),
            ApprovalKind::Other,
            Escalation::None,
            "read_file",
            serde_json::json!({ "Path": expected }),
        );
        req.capability = Some(ToolCapability::Read);
        assert!(
            matches!(
                decide_escalation_with_roots(
                    &req,
                    &agy_spec.policy,
                    fx.preset_cfg.preset,
                    None,
                    Some(&agy_spec.sandbox.writable_roots),
                ),
                EscalationDisposition::AutoDeny { .. }
            ),
            "Agy policy must auto-deny reading host credential `{expected}`"
        );
    }
    for agy_cfg in [
        None,
        Some(CredentialDenyFixture::sp(&fx.fake_home.join(".gemini"))),
    ] {
        let agy_ctx = fx.launch_ctx("/usr/local/bin/agy", None, agy_cfg);
        assert!(org_agent_runtime_acp::AgyRuntime::new()
            .plan_session(&agy_spec, &agy_ctx)
            .is_ok());
    }
}

#[test]
fn session_manager_build_employee_preset_propagates_host_credential_denies() {
    let Some(real_home) = std::env::var_os("HOME") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let ws_spec = CredentialDenyFixture::sp(dir.path());
    let office = std::sync::Arc::new(org_office::Office::for_test(
        org_office::TestOffice::default(),
    ));
    let sock = tempfile::tempdir().unwrap();
    let mgr = super::SessionManager::new(
        std::sync::Arc::clone(&office),
        super::SessionManagerConfig::production(sock.path().join("office.sock")),
    );
    let me = office.list_employees().unwrap()[0].id.as_str().to_owned();
    let emp_cfg = mgr
        .build_employee_preset_cfg(
            &me,
            PermissionPreset::AutonomousSandboxed,
            true,
            &ws_spec,
            false,
        )
        .unwrap();
    let real_home = PathBuf::from(real_home);
    for rel in [
        ".claude/.credentials.json",
        ".codex/auth.json",
        ".gemini/antigravity-cli/antigravity-oauth-token",
        ".gemini/oauth_creds.json",
        ".gemini/google_accounts.json",
        ".gemini/mcp-oauth-tokens.json",
        ".gemini/settings.json",
        ".gemini/.env",
        ".gemini/**",
        ".config/gemini/**",
        ".kimi/**",
        ".config/kimi/**",
        ".pi/**",
        ".config/pi/**",
    ] {
        let expected = real_home.join(rel).display().to_string();
        assert!(
            emp_cfg
                .sandbox
                .deny_read
                .iter()
                .any(|p| p.as_str() == expected),
            "SessionManager sandbox deny_read missing `{expected}`"
        );
    }
}

#[test]
fn host_credential_directory_denies_cover_gemini_kimi_pi_and_gate_dot_gemini_on_agy_host_auth() {
    let dir = tempfile::tempdir().unwrap();
    let fake_home = dir.path().canonicalize().unwrap().join("host-home");
    std::fs::create_dir_all(fake_home.join(".kimi")).unwrap();
    std::fs::create_dir_all(fake_home.join(".gemini")).unwrap();
    let runtimes = crate::runtime_registry::RuntimeRegistry::production();

    // 1. When host Agy auth is NOT active (`active_host_config_subdir = None`):
    //    `~/.gemini/**` AND all other vendor config dirs + specific secret files are denied.
    let mut denies_no_host_auth = Vec::new();
    append_runtime_credential_denies_for_home(
        &runtimes,
        &fake_home,
        None,
        &mut denies_no_host_auth,
    );
    fn as_strs(v: &[PathPattern]) -> Vec<&str> {
        v.iter().map(PathPattern::as_str).collect()
    }
    let strs_none = as_strs(&denies_no_host_auth);
    for rel in [
        ".gemini/**",
        ".gemini/antigravity-cli/antigravity-oauth-token",
        ".gemini/oauth_creds.json",
        ".gemini/google_accounts.json",
        ".gemini/mcp-oauth-tokens.json",
        ".gemini/settings.json",
        ".gemini/.env",
        ".config/gemini/**",
        ".kimi/**",
        ".config/kimi/**",
        ".pi/**",
        ".config/pi/**",
        ".codex/**",
        ".codex/auth.json",
        ".claude/.credentials.json",
    ] {
        let expected = fake_home.join(rel).display().to_string();
        assert!(
            strs_none.contains(&expected.as_str()),
            "missing deny `{expected}` when host auth inactive: {strs_none:?}"
        );
    }

    // 2. When host Agy auth IS active (`active_host_config_subdir = Some(".gemini")`):
    //    broad `~/.gemini/**` is omitted so Agy reads its own runtime config, while every secret
    //    file inside `~/.gemini` AND every other vendor directory remain denied.
    let mut denies_agy_host_auth = Vec::new();
    append_runtime_credential_denies_for_home(
        &runtimes,
        &fake_home,
        Some(".gemini"),
        &mut denies_agy_host_auth,
    );
    let strs_agy = as_strs(&denies_agy_host_auth);
    let dot_gemini_glob = fake_home.join(".gemini/**").display().to_string();
    assert!(
        !strs_agy.contains(&dot_gemini_glob.as_str()),
        "host Agy auth must not blanket-deny `{dot_gemini_glob}`: {strs_agy:?}"
    );
    for rel in [
        ".gemini/antigravity-cli/antigravity-oauth-token",
        ".gemini/oauth_creds.json",
        ".gemini/google_accounts.json",
        ".gemini/mcp-oauth-tokens.json",
        ".gemini/settings.json",
        ".gemini/.env",
        ".config/gemini/**",
        ".kimi/**",
        ".config/kimi/**",
        ".pi/**",
        ".config/pi/**",
        ".codex/**",
        ".codex/auth.json",
    ] {
        let expected = fake_home.join(rel).display().to_string();
        assert!(
            strs_agy.contains(&expected.as_str()),
            "missing deny `{expected}` when host Agy auth active: {strs_agy:?}"
        );
    }

    // 3. Linux bwrap pruning cleanly normalizes existing dirs (`.kimi/**` -> `.kimi`, `.gemini/**`
    //    -> `.gemini`) and prunes absent dirs (`.pi/**`, `.config/gemini/**`) without stubs.
    let ws = dir.path().canonicalize().unwrap().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let ws_spec = CredentialDenyFixture::sp(&ws);
    let preset_cfg = build_session_policy(
        PermissionPreset::AutonomousSandboxed,
        true,
        &ws_spec,
        None,
        &denies_no_host_auth,
        1,
    )
    .unwrap();
    let mut spec = SessionSpec {
        runtime: RuntimeId::try_from("claude").unwrap(),
        kind: SessionKind::Home {},
        agent: AgentIdentity {
            name: AgentName::try_from("eng").unwrap(),
            description: "Engineer".to_owned(),
            prompt: "Engineer".to_owned(),
        },
        model: None,
        effort: None,
        workspace: ws_spec,
        read_only_dirs: Vec::new(),
        instructions: String::new(),
        repository_instructions: String::new(),
        permission_mode: preset_cfg.permission_mode,
        policy: preset_cfg.policy,
        sandbox: preset_cfg.sandbox,
        mcp_servers: Default::default(),
        tools: preset_cfg.allowed_tools,
        operator_shell_prefixes: Vec::new(),
    };
    apply_linux_claude_bwrap_pruning(&mut spec);
    let bwrap_read: Vec<&str> = spec
        .sandbox
        .deny_read
        .iter()
        .map(PathPattern::as_str)
        .collect();
    assert!(bwrap_read.contains(&fake_home.join(".kimi").to_str().unwrap()));
    assert!(bwrap_read.contains(&fake_home.join(".gemini").to_str().unwrap()));
    assert!(!bwrap_read.iter().any(|p| p.contains(".pi")));
    assert!(!bwrap_read.iter().any(|p| p.contains(".config/gemini")));
}

#[test]
fn managed_session_environment_exports_agent_os_format_json() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let helper_dir = root.join("helpers");
    let home_dir = root.join("home");
    let ws_dir = root.join("workspace");
    let tmp_dir = root.join("tmp");
    for d in [&helper_dir, &home_dir, &ws_dir, &tmp_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let binding_file = tmp_dir.join("session-binding.v1");
    std::fs::write(&binding_file, b"tok").unwrap();

    let office = std::sync::Arc::new(org_office::Office::for_test(
        org_office::TestOffice::default(),
    ));
    let mut cfg = super::SessionManagerConfig::production(root.join("office.sock"));
    cfg.helper_dir = Some(helper_dir);
    let mgr = super::SessionManager::new(office, cfg);

    assert!(
        office_env_names()
            .iter()
            .any(|name| name.as_str() == "AGENT_OS_FORMAT"),
        "office_env_names must declare AGENT_OS_FORMAT so runtimes pass it through"
    );

    let env = mgr
        .build_environment(super::environment::SessionEnvInput {
            home: &home_dir,
            agent_base: None,
            workspace: &ws_dir,
            tmpdir: &tmp_dir,
            employee_id: "0193a5c0-0000-7000-8000-000000000010",
            employee_name: "Backend Agent",
            employee_handle: "backend",
            session_id: "0193a5c0-0000-7000-8000-000000000020",
            token: "test-session-token",
            binding_file: &binding_file,
            sandbox_enabled: true,
            operator: false,
        })
        .expect("build_environment should succeed with AGENT_OS_FORMAT");

    let debug_names = format!("{env:?}");
    assert!(
        debug_names.contains("AGENT_OS_FORMAT"),
        "managed runtime env must export AGENT_OS_FORMAT: {debug_names}"
    );
}

#[test]
fn task135_split_cargo_registry_never_symlinks_host_src_even_if_cache_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let host_cargo = root.join("host-cargo");
    let agent_home = root.join("agent-home");
    std::fs::create_dir_all(host_cargo.join("registry/index")).unwrap();
    std::fs::create_dir_all(host_cargo.join("registry/src")).unwrap();
    org_platform::fs::create_owner_only_dir_all(&agent_home).unwrap();

    // Case 1: host `registry/cache` is absent while host `registry/src` exists.
    let cargo_home =
        super::rust_toolchain::link_host_rust_caches(&agent_home, None, Some(&host_cargo), &[])
            .expect("split cargo home");
    let src_path = cargo_home.join("registry/src");
    let meta = std::fs::symlink_metadata(&src_path).expect("registry/src exists");
    assert!(
        meta.file_type().is_dir() && !meta.file_type().is_symlink(),
        "agent registry/src must be a real writable directory, never a symlink to host src"
    );

    // Case 2: host `registry/cache` exists, but agent plants a regular file at
    // `<agent_home>/.cargo/registry/cache` to make cache linking return false.
    std::fs::create_dir_all(host_cargo.join("registry/cache")).unwrap();
    let planted = cargo_home.join("registry/cache");
    let _ = std::fs::remove_file(&planted);
    std::fs::write(&planted, b"planted-by-agent").unwrap();
    let _ = super::rust_toolchain::link_host_rust_caches(&agent_home, None, Some(&host_cargo), &[])
        .expect("re-prepare split cargo home");
    let meta2 = std::fs::symlink_metadata(&src_path).expect("registry/src still exists");
    assert!(
        meta2.file_type().is_dir() && !meta2.file_type().is_symlink(),
        "planted registry/cache file must never trigger fallback symlinking of host registry/src"
    );
}
