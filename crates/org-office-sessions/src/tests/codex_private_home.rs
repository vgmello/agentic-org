//! Security & isolation regression tests for host-auth `codex-sub` (`TASK-456`):
//! - `CODEX_HOME` / `LaunchContext::config_dir` points at `<agent_home>/.codex`, never host `~/.codex`
//! - Shared host `~/.codex` stays untouched and denied (`"none"`) in both Linux `bwrap` and macOS
//!   Seatbelt-style `permissions.office.filesystem` profiles + `policy.deny`
//! - Staged private `<agent_home>/.codex/auth.json` (`0600`) stays `"none"` in sandbox profiles
//!   and `policy.deny`, while private transcripts under `<agent_home>/.codex/sessions/` are
//!   discovered and redacted cleanly without leaking across agents or to host `~/.codex/sessions`
//! - Symlink escapes fail closed, and switching away from host-auth `codex-sub` cleans up staged
//!   private credentials while preserving agent transcripts.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use org_agent_runtime::{
    AgentIdentity, AgentName, AgentRuntime as _, ApprovalId, ApprovalKind, ApprovalRequest,
    Escalation, LaunchContext, SessionKind, SessionSpec, SpecPath, ToolCapability,
};
use org_office::organization_family::records::PermissionPreset;
use org_office::{Office, TestOffice};
use org_proto::ErrorCode;

use crate::manager::{
    active_host_config_subdir, append_private_runtime_credential_denies,
    append_runtime_credential_denies_for_home, resolve_launch_config_dir_with_home, LocalOsSandbox,
    SandboxPlan, SandboxRunner, SessionManager, SessionManagerConfig,
};
use crate::preset::{build_session_policy, decide_escalation_with_roots, EscalationDisposition};
use crate::runtime_registry::RuntimeRegistry;

fn make_private_dir(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn sp(path: &Path) -> SpecPath {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    SpecPath::try_from(canon.to_str().unwrap()).unwrap()
}

fn assert_policy_auto_denies_path(
    policy: &org_agent_runtime::PermissionPolicy,
    preset: PermissionPreset,
    writable_roots: &[SpecPath],
    target: &Path,
) {
    for (tool, cap) in [
        ("read_file", ToolCapability::Read),
        ("apply_patch", ToolCapability::Edit),
    ] {
        let mut req = ApprovalRequest::new(
            ApprovalId::new("req-task456"),
            ApprovalKind::Other,
            Escalation::None,
            tool,
            serde_json::json!({ "path": target.to_str().unwrap() }),
        );
        req.capability = Some(cap);
        assert!(
            matches!(
                decide_escalation_with_roots(&req, policy, preset, None, Some(writable_roots)),
                EscalationDisposition::AutoDeny { .. }
            ),
            "policy must auto-deny {tool} on {}",
            target.display()
        );
    }
}

#[test]
fn task456_host_auth_codex_sub_isolates_codex_home_denies_host_dot_codex_and_discovers_redacted_transcripts(
) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let host_home = root.join("host-home");
    let host_codex = host_home.join(".codex");
    let host_sessions = host_codex.join("sessions/2026/12/05");
    make_private_dir(&host_sessions);
    let host_auth = host_codex.join("auth.json");
    fs::write(
        &host_auth,
        br#"{"tokens":{"access_token":"eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJob3N0In0.sig123456"}}"#,
    )
    .unwrap();
    fs::set_permissions(&host_auth, fs::Permissions::from_mode(0o600)).unwrap();
    let host_rollout = host_sessions.join("rollout-host.jsonl");
    let host_rollout_body = serde_json::json!({
        "type": "session_meta",
        "timestamp": "2026-12-05T01:00:00Z",
        "payload": { "id": "host-session-001", "cli_version": "0.171.0" }
    })
    .to_string();
    fs::write(&host_rollout, format!("{host_rollout_body}\n")).unwrap();

    let office = Office::for_test(TestOffice::default());
    let agent_a = "01a20000-0000-7000-8000-00000000000a";
    let agent_b = "01a20000-0000-7000-8000-00000000000b";
    let agent_a_home = office
        .ensure_private_home(agent_a)
        .unwrap()
        .canonicalize()
        .unwrap();
    let agent_b_home = office
        .ensure_private_home(agent_b)
        .unwrap()
        .canonicalize()
        .unwrap();
    let rt_dir = root.join("rt");
    let tmp_dir = root.join("tmp");
    make_private_dir(&rt_dir);
    make_private_dir(&tmp_dir);

    let runtimes = RuntimeRegistry::production();
    let codex = org_agent_runtime_codex::CodexRuntime::new();
    let codex_profile = codex.host_profile();
    assert!(codex_profile.isolates_host_config_in_private_home);
    assert_eq!(active_host_config_subdir(codex_profile, true), None);

    // 1. Resolve launch config_dir for host-auth `codex-sub`: points strictly inside
    //    `<agent_a_home>/.codex`, NEVER host `~/.codex`.
    let config_dir = resolve_launch_config_dir_with_home(
        &runtimes,
        codex_profile,
        &agent_a_home,
        Some(&host_home),
        true,
    )
    .unwrap()
    .expect("host-auth codex-sub must set private config_dir");
    let private_codex = agent_a_home.join(".codex");
    let private_auth = private_codex.join("auth.json");
    assert_eq!(config_dir.as_str(), private_codex.to_str().unwrap());
    assert_ne!(config_dir.as_str(), host_codex.to_str().unwrap());
    assert!(private_auth.is_file());
    assert_eq!(
        fs::symlink_metadata(&private_auth)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(private_codex.join("sessions").is_dir());

    // 2. Build sandbox denies using the same active_host_config_subdir + private credential denies.
    let mut denies = Vec::new();
    append_runtime_credential_denies_for_home(
        &runtimes,
        &host_home,
        active_host_config_subdir(codex_profile, true),
        &mut denies,
    );
    append_private_runtime_credential_denies(&runtimes, &agent_a_home, &mut denies);

    let ws_spec = sp(&agent_a_home);
    let preset_cfg = build_session_policy(
        PermissionPreset::AutonomousSandboxed,
        true,
        &ws_spec,
        None,
        &denies,
        1,
    )
    .unwrap();

    // Approval bridge policy blocks both shared host `~/.codex` and private staged `auth.json`.
    assert_policy_auto_denies_path(
        &preset_cfg.policy,
        preset_cfg.preset,
        &preset_cfg.sandbox.writable_roots,
        &host_rollout,
    );
    assert_policy_auto_denies_path(
        &preset_cfg.policy,
        preset_cfg.preset,
        &preset_cfg.sandbox.writable_roots,
        &host_auth,
    );
    assert_policy_auto_denies_path(
        &preset_cfg.policy,
        preset_cfg.preset,
        &preset_cfg.sandbox.writable_roots,
        &private_auth,
    );

    let base_spec = SessionSpec {
        runtime: codex.id(),
        kind: SessionKind::Home {},
        agent: AgentIdentity {
            name: AgentName::try_from("plat-eng").unwrap(),
            description: "Platform Engineer".into(),
            prompt: "You are Platform Engineer.".into(),
        },
        model: None,
        effort: None,
        workspace: ws_spec,
        read_only_dirs: Vec::new(),
        instructions: String::new(),
        repository_instructions: String::new(),
        permission_mode: preset_cfg.permission_mode,
        policy: preset_cfg.policy.clone(),
        sandbox: preset_cfg.sandbox.clone(),
        mcp_servers: Default::default(),
        tools: preset_cfg.allowed_tools.clone(),
        operator_shell_prefixes: Vec::new(),
    };
    let ctx = LaunchContext {
        runtime_path: std::path::PathBuf::from("/usr/local/bin/codex"),
        runtime_version: None,
        runtime_dir: sp(&rt_dir),
        tmpdir: sp(&tmp_dir),
        office_env_names: Vec::new(),
        new_session_id: None,
        resume: None,
        config_dir: Some(config_dir),
    };

    // 3. Verify BOTH macOS Seatbelt-style (unpruned) AND Linux `bwrap`-pruned Codex launch plans:
    //    - `CODEX_HOME` is `<agent_a_home>/.codex`
    //    - shared host `~/.codex` is `"none"` (both read- and write-denied)
    //    - private `<agent_a_home>/.codex` is `"read"` and private `auth.json` is `"none"`
    let mut bwrap_spec = base_spec.clone();
    let bwrap_plan = SandboxPlan::linux_bwrap(BTreeSet::new())
        .with_narrow_policy_on_prune(!codex_profile.keeps_allow_on_mount_mask_prune);
    LocalOsSandbox.adapt_session_spec(&bwrap_plan, &mut bwrap_spec);

    for (label, spec) in [("macos-seatbelt", base_spec), ("linux-bwrap", bwrap_spec)] {
        let (launch, _) = codex.plan_session(&spec, &ctx).unwrap();
        let codex_home_env = launch
            .env_add
            .iter()
            .find(|(k, _)| k.as_str() == "CODEX_HOME")
            .map(|(_, v)| v.as_str());
        assert_eq!(
            codex_home_env,
            Some(private_codex.to_str().unwrap()),
            "{label}: CODEX_HOME must point to private agent home"
        );
        let fs_arg = launch
            .args
            .iter()
            .find(|a| a.starts_with("permissions.office.filesystem="))
            .expect("permissions.office.filesystem override");
        let host_codex_none = format!(
            "{}=\"none\"",
            serde_json::to_string(host_codex.to_str().unwrap()).unwrap()
        );
        let private_codex_read = format!(
            "{}=\"read\"",
            serde_json::to_string(private_codex.to_str().unwrap()).unwrap()
        );
        let private_codex_write = format!(
            "{}=\"write\"",
            serde_json::to_string(private_codex.to_str().unwrap()).unwrap()
        );
        let private_auth_none = format!(
            "{}=\"none\"",
            serde_json::to_string(private_auth.to_str().unwrap()).unwrap()
        );
        assert!(
            fs_arg.contains(&host_codex_none),
            "{label}: shared host ~/.codex must be denied (`none`): {fs_arg}"
        );
        assert!(
            fs_arg.contains(&private_codex_read) && !fs_arg.contains(&private_codex_write),
            "{label}: private .codex must stay read-only to agent tools: {fs_arg}"
        );
        assert!(
            fs_arg.contains(&private_auth_none),
            "{label}: private staged auth.json must be read-denied (`none`) to agent tools: {fs_arg}"
        );
    }

    // 4. Write a rollout transcript where `CODEX_HOME` points (`<agent_a_home>/.codex/sessions/`)
    //    and verify transcript discovery + secret redaction + zero host/cross-agent leakage.
    let agent_rollout_dir = private_codex.join("sessions/2026/12/05");
    make_private_dir(&agent_rollout_dir);
    let active_secret = "tok-agent-session-secret-456";
    let agent_rollout = agent_rollout_dir.join("rollout-agent-a.jsonl");
    let raw_rollout = [
        serde_json::json!({
            "type": "session_meta",
            "timestamp": "2026-12-05T04:00:00Z",
            "payload": { "id": "agent-a-session-456", "cli_version": "0.171.0" }
        })
        .to_string(),
        serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-12-05T04:00:01Z",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": format!("Check secret sk-live-secret-99999999 and {active_secret}")}]
            }
        })
        .to_string(),
        serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-12-05T04:00:02Z",
            "payload": {
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "Done in private home."}]
            }
        })
        .to_string(),
    ]
    .join("\n");
    fs::write(&agent_rollout, format!("{raw_rollout}\n")).unwrap();

    let parsers = runtimes.transcript_parsers();
    let listed_a = crate::transcript::list_agent_sessions(
        agent_a,
        &agent_a_home,
        &parsers,
        Some("agent-a-session-456"),
        None,
        &[active_secret],
    );
    assert_eq!(listed_a.sessions.len(), 1);
    assert_eq!(listed_a.sessions[0].session_id, "agent-a-session-456");
    let transcript_a = crate::transcript::load_agent_transcript(
        agent_a,
        &agent_a_home,
        &parsers,
        Some("agent-a-session-456"),
        Some("agent-a-session-456"),
        crate::transcript::TranscriptQuery::default(),
        &[active_secret],
    )
    .unwrap()
    .expect("private Codex transcript must be discovered");
    let joined_text: String = transcript_a
        .entries
        .iter()
        .filter_map(|e| e.text.as_deref())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined_text.contains("Done in private home."),
        "{joined_text}"
    );
    assert!(joined_text.contains("[REDACTED]"), "{joined_text}");
    assert!(
        !joined_text.contains("sk-live-secret-99999999") && !joined_text.contains(active_secret),
        "transcript redaction leaked a secret: {joined_text}"
    );

    // Sibling agent sees zero sessions, and shared host `~/.codex/sessions` is untouched.
    let listed_b =
        crate::transcript::list_agent_sessions(agent_b, &agent_b_home, &parsers, None, None, &[]);
    assert!(listed_b.sessions.is_empty());
    let host_entries: Vec<String> = fs::read_dir(&host_sessions)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(host_entries, vec!["rollout-host.jsonl".to_owned()]);
}

#[test]
fn task456_host_auth_codex_sub_refuses_symlink_escapes_and_cleans_up_on_runtime_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let host_home = root.join("host-home");
    let host_codex = host_home.join(".codex");
    let host_sessions = host_codex.join("sessions");
    make_private_dir(&host_sessions);
    fs::write(host_codex.join("auth.json"), b"{\"tokens\":{}}").unwrap();

    let runtimes = RuntimeRegistry::production();
    let codex = org_agent_runtime_codex::CodexRuntime::new();
    let claude = org_agent_runtime_claude::ClaudeRuntime::new();
    let agy = org_agent_runtime_acp::AgyRuntime::new();

    // Agy keeps its existing outer-bwrap overlay exemption (`Some(".gemini")`), while Codex never
    // exempts shared host `~/.codex`.
    assert_eq!(
        active_host_config_subdir(agy.host_profile(), true),
        Some(".gemini")
    );
    assert_eq!(active_host_config_subdir(codex.host_profile(), true), None);

    // 1. Symlink escape `<agent_home>/.codex -> <host_home>/.codex` fails closed.
    let sym_agent = root.join("sym-agent");
    make_private_dir(&sym_agent);
    org_platform::fs::create_symlink(&host_codex, &sym_agent.join(".codex")).unwrap();
    let err = resolve_launch_config_dir_with_home(
        &runtimes,
        codex.host_profile(),
        &sym_agent,
        Some(&host_home),
        true,
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::StorageError);

    // 2. Symlink escape `<agent_home>/.codex/sessions -> <host_home>/.codex/sessions` fails closed.
    let sym_sessions_agent = root.join("sym-sessions-agent");
    make_private_dir(&sym_sessions_agent.join(".codex"));
    org_platform::fs::create_symlink(&host_sessions, &sym_sessions_agent.join(".codex/sessions"))
        .unwrap();
    let err = resolve_launch_config_dir_with_home(
        &runtimes,
        codex.host_profile(),
        &sym_sessions_agent,
        Some(&host_home),
        true,
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::StorageError);

    // 3. Switching from host-auth `codex-sub` to Claude removes staged `<agent_home>/.codex/auth.json`
    //    while preserving `<agent_home>/.codex/sessions/` transcripts, and SessionManager denies
    //    `<agent_home>/.codex/auth.json` for the employee across runtimes.
    let office = std::sync::Arc::new(Office::for_test(TestOffice::default()));
    let emp_id = office.list_employees().unwrap()[0].id.as_str().to_owned();
    let agent_home = office
        .ensure_private_home(&emp_id)
        .unwrap()
        .canonicalize()
        .unwrap();
    resolve_launch_config_dir_with_home(
        &runtimes,
        codex.host_profile(),
        &agent_home,
        Some(&host_home),
        true,
    )
    .unwrap();
    let private_auth = agent_home.join(".codex/auth.json");
    let private_transcript = agent_home.join(".codex/sessions/rollout-keep.jsonl");
    fs::write(&private_transcript, b"{}\n").unwrap();
    assert!(private_auth.is_file());

    let sock = tempfile::tempdir().unwrap();
    let mgr = SessionManager::new(
        std::sync::Arc::clone(&office),
        SessionManagerConfig::production(sock.path().join("office.sock")),
    );
    let globs = mgr.denied_office_globs_for_runtime(Some(&emp_id), None);
    assert!(
        globs
            .iter()
            .any(|p| p.as_str() == private_auth.to_str().unwrap()),
        "SessionManager must deny staged private auth.json: {globs:?}"
    );

    let claude_cfg = resolve_launch_config_dir_with_home(
        &runtimes,
        claude.host_profile(),
        &agent_home,
        Some(&host_home),
        false,
    )
    .unwrap();
    assert!(claude_cfg.is_none());
    assert!(!private_auth.exists());
    assert!(private_transcript.is_file());
}

#[test]
fn task456_private_credential_denies_canonicalize_symlinked_agent_home_ancestor() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let real_parent = root.join("private/var/folders/office/agents");
    let real_home = real_parent.join("agent-1/home");
    make_private_dir(&real_home);

    // Simulate a macOS `/var -> /private/var` ancestor alias pointing at `real_parent`.
    let alias_parent = root.join("var-alias");
    org_platform::fs::create_symlink(&real_parent, &alias_parent).unwrap();
    let uncanonical_home = alias_parent.join("agent-1/home");

    let runtimes = RuntimeRegistry::production();
    let mut denies = Vec::new();
    append_private_runtime_credential_denies(&runtimes, &uncanonical_home, &mut denies);

    let canonical_auth = real_home.join(".codex/auth.json");
    let alias_auth = uncanonical_home.join(".codex/auth.json");
    assert!(
        denies
            .iter()
            .any(|p| p.as_str() == canonical_auth.to_str().unwrap()),
        "canonical private auth.json must be denied: {denies:?}"
    );
    assert!(
        !denies
            .iter()
            .any(|p| p.as_str() == alias_auth.to_str().unwrap()),
        "uncanonical alias path must NOT be emitted alongside canonical writable root: {denies:?}"
    );
}
