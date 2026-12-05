//! Real-process session RPCs, native adapters, process injection, and task wakes.

use super::*;
use crate::manager::{
    LocalOsSandbox, SandboxPlan, SandboxPrepareContext, SandboxRunner, SandboxVerifyContext,
};

/// Test-only [`SandboxRunner`] that delegates all launch/staleness/sibling checks to
/// [`LocalOsSandbox`] without wrapping fake `#!/bin/sh` stubs under `/tmp` in an outer OS
/// sandbox namespace (which mounts an ephemeral `/tmp` and blocks side-channel test captures).
struct FakeCliSandbox;

impl SandboxRunner for FakeCliSandbox {
    fn prepare_launch(
        &self,
        ctx: &SandboxPrepareContext<'_>,
    ) -> Result<SandboxPlan, org_proto::ApiError> {
        LocalOsSandbox
            .prepare_launch(ctx)
            .map(|plan| plan.with_outer_sandbox(false))
    }

    fn adapt_session_spec(&self, plan: &SandboxPlan, spec: &mut SessionSpec) {
        LocalOsSandbox.adapt_session_spec(plan, spec);
    }

    fn verify_before_spawn(
        &self,
        ctx: &SandboxVerifyContext<'_>,
        plan: &SandboxPlan,
    ) -> Result<(), org_proto::ApiError> {
        LocalOsSandbox.verify_before_spawn(ctx, plan)
    }

    fn is_plan_stale(&self, office: &Office, employee_id: &str, plan: &SandboxPlan) -> bool {
        LocalOsSandbox.is_plan_stale(office, employee_id, plan)
    }

    fn enforce_sibling_isolation(
        &self,
        mgr: &SessionManager,
        starting_emp_id: &str,
    ) -> Result<(), org_proto::ApiError> {
        LocalOsSandbox.enforce_sibling_isolation(mgr, starting_emp_id)
    }
}

#[test]
fn c4_session_list_and_transcript_rpcs_enforce_auth_and_redaction() {
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner_id = office.owner_member_id().to_owned();
    let snap = office.org_snapshot().unwrap();
    let hr_agent_id = snap
        .members
        .iter()
        .find(|m| m.kind == org_proto::org::MemberKind::Agent)
        .expect("built-in HR agent exists")
        .id
        .clone();

    let home = office.ensure_private_home(&hr_agent_id).unwrap();
    let proj_dir = home.join(".claude/projects/-workspace");
    fs::create_dir_all(&proj_dir).unwrap();
    let sample = [
        r#"{"type":"user","timestamp":"2026-11-22T04:00:00Z","message":{"role":"user","content":"Check sk-ant-api03-SECRETVALUE12345"}}"#,
        r#"{"type":"assistant","timestamp":"2026-11-22T04:00:01Z","message":{"model":"claude-sonnet-4-6","content":[{"type":"text","text":"Checked."},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"README.md"}}]}}"#,
    ]
    .join("\n");
    fs::write(proj_dir.join("sess-hr-1.jsonl"), sample).unwrap();

    let sock_dir = tempfile::tempdir().unwrap();
    let cfg = SessionManagerConfig::production(sock_dir.path().join("office.sock"));
    let manager = SessionManager::new(Arc::clone(&office), cfg);

    // Owner lists sessions for HR agent.
    let list_req = Request::new::<org_proto::sessions::MemberSessionList>(
        1,
        &org_proto::sessions::MemberSessionListParams {
            employee_id: Some(hr_agent_id.clone()),
            limit: Some(10),
        },
    )
    .unwrap();
    let list_resp = manager.dispatch_rpc(Some(&owner_id), &list_req).unwrap();
    let listed: org_proto::sessions::SessionListResult = match list_resp.outcome {
        org_proto::Outcome::Result(v) => serde_json::from_value(v).unwrap(),
        org_proto::Outcome::Error(e) => panic!("list failed: {e:?}"),
    };
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].session_id, "sess-hr-1");
    assert!(!listed.sessions[0]
        .preview
        .as_deref()
        .unwrap_or("")
        .contains("SECRETVALUE12345"));

    // Owner reads transcript with toggles.
    let tx_req = Request::new::<org_proto::sessions::MemberSessionTranscript>(
        2,
        &org_proto::sessions::MemberSessionTranscriptParams {
            employee_id: Some(hr_agent_id.clone()),
            session_id: Some("sess-hr-1".into()),
            include_tool_calls: Some(false),
            include_file_changes: Some(true),
            include_subagents: Some(true),
            cursor: Some(0),
            limit: Some(50),
        },
    )
    .unwrap();
    let tx_resp = manager.dispatch_rpc(Some(&owner_id), &tx_req).unwrap();
    let tx: org_proto::sessions::SessionTranscriptResult = match tx_resp.outcome {
        org_proto::Outcome::Result(v) => serde_json::from_value(v).unwrap(),
        org_proto::Outcome::Error(e) => panic!("transcript failed: {e:?}"),
    };
    assert_eq!(tx.session_id, "sess-hr-1");
    assert_eq!(tx.files.len(), 1);
    assert_eq!(tx.files[0].path, "README.md");
    assert!(tx
        .entries
        .iter()
        .all(|e| e.kind != org_proto::sessions::TranscriptEntryKind::ToolCall));
    assert!(!serde_json::to_string(&tx)
        .unwrap()
        .contains("SECRETVALUE12345"));

    // The agent retains access to its own transcript.
    assert!(matches!(
        manager
            .dispatch_rpc(Some(&hr_agent_id), &tx_req)
            .unwrap()
            .outcome,
        org_proto::Outcome::Result(_)
    ));

    // Unbound caller and path-traversal session_id are refused.
    let unbound = manager.dispatch_rpc(None, &tx_req).unwrap();
    assert!(matches!(
        unbound.outcome,
        org_proto::Outcome::Error(e) if e.code == org_proto::ErrorCode::NotAuthorized
    ));
    let bad_sid = Request::new::<org_proto::sessions::MemberSessionTranscript>(
        3,
        &org_proto::sessions::MemberSessionTranscriptParams {
            employee_id: Some(hr_agent_id.clone()),
            session_id: Some("../etc/passwd".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let bad_resp = manager.dispatch_rpc(Some(&owner_id), &bad_sid).unwrap();
    assert!(matches!(
        bad_resp.outcome,
        org_proto::Outcome::Error(e) if e.code == org_proto::ErrorCode::InvalidRequest
    ));

    // Another agent cannot inspect HR's transcript.
    let fake_other_agent = new_uuid_v7();
    let cross = manager
        .dispatch_rpc(Some(&fake_other_agent), &tx_req)
        .unwrap();
    assert!(matches!(
        cross.outcome,
        org_proto::Outcome::Error(e) if e.code == org_proto::ErrorCode::NotAuthorized
    ));
}

#[test]
fn real_process_fake_cli_runs_native_agy_and_codex_adapters_end_to_end() {
    let _ = org_platform::process::harden_self();
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner_id = office.owner_member_id().to_owned();
    let root_team_id = office.org_snapshot().unwrap().teams[0].id.clone();

    let (agy_id, agy_conn_id) = hire_agent_with_runtime(
        &office,
        &owner_id,
        &root_team_id,
        "google",
        "agy",
        "neo-agy",
        "gemini-2.5-pro",
    );
    let (codex_id, codex_conn_id) = hire_agent_with_runtime(
        &office,
        &owner_id,
        &root_team_id,
        "openai",
        "codex",
        "gpt-codex",
        "gpt-5.4",
    );

    let bin_dir = tempfile::tempdir().unwrap();
    // Because enforces_deny_rules=false and fixed denies exist, workspace_edits narrows
    // to Ask ("ask" on Agy, "workspace-write" + "on-request" on Codex).
    let fake_agy = write_fake_cli(
        bin_dir.path(),
        "agy",
        r#"#!/bin/sh
if [ "$1" = "acp" ] && [ "$2" = "--login" ]; then
  gemini_dir=""
  while [ "$#" -gt 0 ]; do
    if [ "$1" = "--gemini-dir" ]; then
      gemini_dir="$2"
      shift 2
      continue
    fi
    shift
  done
  echo "Open this link in a browser to log in with Google:"
  echo ""
  echo "  https://accounts.google.com/o/oauth2/auth?client_id=test&state=live"
  echo ""
  echo "Then paste the authorization code:"
  read -r code
  mkdir -p "$gemini_dir/antigravity-cli"
  printf '%s' "$code" > "$gemini_dir/antigravity-cli/antigravity-oauth-token"
  exit 0
fi
read init_line
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"antigravity","version":"1.5.17"}}}'
read open_line
echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"agy-live-1","models":{"currentModelId":"gemini-2.5-pro"},"modes":{"currentModeId":"default"}}}'
read prompt_line
mkdir -p "$HOME/.gemini/antigravity-cli/brain/agy-live-1/.system_generated/logs"
printf '{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-11-22T06:00:00Z","content":"Transcript leak key=%s"}\n' "$GEMINI_API_KEY" > "$HOME/.gemini/antigravity-cli/brain/agy-live-1/.system_generated/logs/transcript.jsonl"
printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy-live-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Agy reply tok=%s key=%s"}}}}\n' "$AGENT_OS_SESSION_TOKEN" "$GEMINI_API_KEY"
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","usage":{"inputTokens":20,"outputTokens":10}}}'
"#,
    );
    let fake_codex = write_fake_cli(
        bin_dir.path(),
        "codex",
        r#"#!/bin/sh
read init_line
echo '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"codex","version":"0.169.0"}}}'
read initialized_line
read thread_line
echo '{"jsonrpc":"2.0","id":2,"result":{"thread":{"id":"codex-live-1"},"activePermissionProfile":{"id":"office","extends":null},"sandbox":{"type":"workspaceWrite","writableRoots":[]},"approvalPolicy":{"granular":{"sandbox_approval":false,"rules":true,"mcp_elicitations":false,"request_permissions":false,"skill_approval":false}}}}'
read turn_line
mkdir -p "$HOME/.codex/sessions/2026/11/22"
printf '{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"Transcript leak key=%s"}}\n' "$OPENAI_API_KEY" > "$HOME/.codex/sessions/2026/11/22/codex-live-1.jsonl"
echo '{"jsonrpc":"2.0","method":"turn/started","params":{"turn":{"id":"t1"}}}'
printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"i1","type":"agentMessage","text":"Codex reply tok=%s key=%s"}}}\n' "$AGENT_OS_SESSION_TOKEN" "$OPENAI_API_KEY"
echo '{"jsonrpc":"2.0","method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":30,"outputTokens":15}}}}'
echo '{"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}'
"#,
    );

    let mut registry = RuntimeRegistry::production();
    registry.register(
        Arc::new(org_agent_runtime_acp::AgyRuntime::new()),
        Some(fake_agy),
    );
    registry.register(
        Arc::new(org_agent_runtime_codex::CodexRuntime::new()),
        Some(fake_codex),
    );
    let sock_dir = tempfile::tempdir().unwrap();
    let mut cfg = SessionManagerConfig::production(sock_dir.path().join("office.sock"));
    cfg.runtimes = registry;
    cfg.helper_dir = Some(bin_dir.path().to_path_buf());
    let manager =
        SessionManager::with_sandbox_runner(Arc::clone(&office), cfg, Arc::new(FakeCliSandbox));

    // Verify CLI enrollment aliases ("agy" and "gpt") and credential vault injection.
    let agy_secret = "AIzaSyAgyTestKeySecretValue987654";
    let codex_secret = "sk-proj-CodexTestKeySecretValue987654";
    let agy_enroll = manager
        .enrollment()
        .start(&owner_id, &agy_conn_id, "agy")
        .expect("agy alias enrollment starts");
    assert_eq!(agy_enroll.state, EnrollmentState::AwaitingCode);
    let agy_done = manager
        .enrollment()
        .submit_code(&owner_id, &agy_conn_id, &agy_enroll.login_id, agy_secret)
        .expect("agy credential stored");
    assert_eq!(agy_done.state, EnrollmentState::Completed);

    let codex_enroll = manager
        .enrollment()
        .start(&owner_id, &codex_conn_id, "gpt")
        .expect("gpt alias enrollment starts");
    assert_eq!(codex_enroll.state, EnrollmentState::PendingBrowser);
    let codex_done = manager
        .enrollment()
        .submit_code(
            &owner_id,
            &codex_conn_id,
            &codex_enroll.login_id,
            codex_secret,
        )
        .expect("codex credential stored");
    assert_eq!(codex_done.state, EnrollmentState::Completed);

    for (agent_id, expected_prefix, expected_sid, secret) in [
        (
            &agy_id,
            "Agy reply tok=[REDACTED] key=[REDACTED]",
            "agy-live-1",
            agy_secret,
        ),
        (
            &codex_id,
            "Codex reply tok=[REDACTED] key=[REDACTED]",
            "codex-live-1",
            codex_secret,
        ),
    ] {
        manager
            .start_session(
                &owner_id,
                &MemberSessionStartParams {
                    command_id: new_uuid_v7(),
                    employee_id: agent_id.clone(),
                    instruction: Some("Say hello".into()),
                    workspace: None,
                    resume_runtime_session_id: None,
                    fresh: false,
                    model: None,
                    effort: None,
                },
            )
            .expect("session started");
        let reply = wait_for_reply(&manager, &owner_id, agent_id);
        assert!(reply.contains(expected_prefix), "unexpected reply: {reply}");
        assert!(!reply.contains(secret), "secret leaked in reply: {reply}");
        let stored = manager.store().read_active_turn(agent_id).unwrap().unwrap();
        assert_eq!(stored.runtime_session_id.as_deref(), Some(expected_sid));

        // Verify C4 transcript list + read with secret redaction for both Agy and Codex.
        let list = manager
            .list_sessions(
                &owner_id,
                &org_proto::sessions::MemberSessionListParams {
                    employee_id: Some(agent_id.clone()),
                    limit: Some(10),
                },
            )
            .expect("list_sessions");
        assert!(
            list.sessions.iter().any(|s| s.session_id == expected_sid),
            "expected {expected_sid} in {:?}",
            list.sessions
        );
        let tx = manager
            .read_session_transcript(
                &owner_id,
                &org_proto::sessions::MemberSessionTranscriptParams {
                    employee_id: Some(agent_id.clone()),
                    session_id: Some(expected_sid.into()),
                    include_tool_calls: Some(true),
                    include_file_changes: Some(true),
                    include_subagents: Some(true),
                    cursor: None,
                    limit: Some(50),
                },
            )
            .expect("read_session_transcript");
        let combined: String = tx
            .entries
            .iter()
            .filter_map(|e| e.text.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            combined.contains("Transcript leak key=[REDACTED]"),
            "unexpected transcript text: {combined}"
        );
        assert!(
            !combined.contains(secret),
            "secret leaked in transcript: {combined}"
        );

        let _ = manager.stop_session(agent_id, "done");
    }
}

#[test]
fn session_launch_injects_effective_processes_and_refuses_mandatory_budget_overflow() {
    use org_proto::processes::{
        DocumentKindWire, DocumentStatusWire, ProcessScopeWire, ProcessWriteParams,
    };

    let _ = org_platform::process::harden_self();
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner_id = office.owner_member_id().to_owned();
    let root_team_id = office.org_snapshot().unwrap().teams[0].id.clone();

    let (agent_id, conn_id) = hire_agent_with_runtime(
        &office,
        &owner_id,
        &root_team_id,
        "google",
        "agy",
        "proc-bot",
        "gemini-2.5-pro",
    );

    // Seed a non-overridable org standard and an overridable guidance process.
    office
        .process_write(
            &owner_id,
            ProcessWriteParams {
                command_id: new_uuid_v7(),
                document_id: None,
                kind: DocumentKindWire::Standard,
                scope: ProcessScopeWire::Organization,
                key: Some("no-secrets".into()),
                title: "Never Log Secrets".into(),
                status: DocumentStatusWire::Current,
                owner_employee_id: Some(owner_id.clone()),
                overridable: false,
                body_markdown: "MANDATORY_SENTINEL: Never print API keys in stdout.".into(),
                expected_revision: None,
            },
        )
        .unwrap()
        .unwrap();

    office
        .process_write(
            &owner_id,
            ProcessWriteParams {
                command_id: new_uuid_v7(),
                document_id: None,
                kind: DocumentKindWire::Process,
                scope: ProcessScopeWire::Organization,
                key: Some("pr-style".into()),
                title: "PR Style Guide".into(),
                status: DocumentStatusWire::Current,
                owner_employee_id: Some(owner_id.clone()),
                overridable: true,
                body_markdown: "GUIDANCE_SENTINEL: Keep PRs concise.".into(),
                expected_revision: None,
            },
        )
        .unwrap()
        .unwrap();

    // Verify rendered instructions include mandatory standard in full and overridable guidance.
    let rendered = office
        .render_agent_process_instructions(
            &agent_id,
            None,
            None,
            std::collections::BTreeMap::new(),
            128 * 1024,
        )
        .unwrap()
        .unwrap();
    assert!(
        rendered
            .text
            .contains("MANDATORY_SENTINEL: Never print API keys in stdout."),
        "mandatory non-overridable standard missing: {}",
        rendered.text
    );
    assert!(
        rendered.text.contains("PR Style Guide"),
        "overridable guidance missing: {}",
        rendered.text
    );

    // Prepare a real SessionManager with a stub agy binary + enrolled credential.
    let tmp = tempfile::tempdir().unwrap();
    let capture_path = tmp.path().join("captured-init.txt");
    let fake_agy = write_fake_cli(
        tmp.path(),
        "agy",
        &format!(
            r#"#!/bin/sh
read init_line
echo '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentInfo":{{"name":"antigravity","version":"1.5.17"}}}}}}'
read open_line
printf '%s\n' "$open_line" > "{capture}"
echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"agy-proc-1","models":{{"currentModelId":"gemini-2.5-pro"}},"modes":{{"currentModeId":"default"}}}}}}'
read prompt_line
echo '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"agy-proc-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Ack"}}}}}}}}'
echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn","usage":{{"inputTokens":5,"outputTokens":2}}}}}}'
"#,
            capture = capture_path.display()
        ),
    );
    let mut registry = RuntimeRegistry::production();
    registry.register(
        Arc::new(org_agent_runtime_acp::AgyRuntime::new()),
        Some(fake_agy),
    );
    let mut cfg = SessionManagerConfig::production(tmp.path().join("office.sock"));
    cfg.runtimes = registry;
    cfg.helper_dir = Some(tmp.path().to_path_buf());
    let manager =
        SessionManager::with_sandbox_runner(Arc::clone(&office), cfg, Arc::new(FakeCliSandbox));

    // Enroll API key credential for the agent's connection so start_session reaches build_instructions.
    let enrolled = manager
        .enrollment()
        .start(&owner_id, &conn_id, "gemini")
        .unwrap();
    manager
        .enrollment()
        .submit_code(
            &owner_id,
            &conn_id,
            &enrolled.login_id,
            "test-gemini-key-for-c5",
        )
        .unwrap();

    // 1. Live launch succeeds and injects the mandatory standard into the runtime's instructions!
    manager
        .start_session(
            &owner_id,
            &MemberSessionStartParams {
                command_id: new_uuid_v7(),
                employee_id: agent_id.clone(),
                instruction: Some("Hello".into()),
                workspace: None,
                resume_runtime_session_id: None,
                fresh: false,
                model: None,
                effort: None,
            },
        )
        .expect("session starts with effective processes");
    let _ = wait_for_reply(&manager, &owner_id, &agent_id);
    let _ = manager.stop_session(&agent_id, "check capture");
    let captured = fs::read_to_string(&capture_path).expect("captured init");
    assert!(
        captured.contains("MANDATORY_SENTINEL: Never print API keys in stdout."),
        "launched runtime did not receive mandatory org standard in instructions: {captured}"
    );
    assert!(
        captured.contains("PR Style Guide"),
        "launched runtime did not receive overridable guidance in instructions: {captured}"
    );

    // 2. Seed a huge non-overridable standard that overflows the 128 KiB launch budget.
    office
        .process_write(
            &owner_id,
            ProcessWriteParams {
                command_id: new_uuid_v7(),
                document_id: None,
                kind: DocumentKindWire::Standard,
                scope: ProcessScopeWire::Organization,
                key: Some("huge-mandatory-policy".into()),
                title: "Oversized Mandatory Policy".into(),
                status: DocumentStatusWire::Current,
                owner_employee_id: Some(owner_id.clone()),
                overridable: false,
                body_markdown: "X".repeat(135 * 1024),
                expected_revision: None,
            },
        )
        .unwrap()
        .unwrap();

    // Launch MUST fail closed when mandatory non-overridable standards exceed budget (doc-34 Decision 4).
    let err = manager
        .start_session(
            &owner_id,
            &MemberSessionStartParams {
                command_id: new_uuid_v7(),
                employee_id: agent_id,
                instruction: Some("Start".into()),
                workspace: None,
                resume_runtime_session_id: None,
                fresh: false,
                model: None,
                effort: None,
            },
        )
        .expect_err("launch must refuse when mandatory standards overflow budget");
    assert_eq!(err.code, org_proto::ErrorCode::InvalidRequest);
    assert!(
        err.message.contains("Oversized Mandatory Policy")
            || err.message.contains("huge-mandatory-policy"),
        "refusal should name offending mandatory doc: {}",
        err.message
    );
}

/// The `_meta.antigravity.systemPrompt.append` of a captured Agy `session/new|resume` line.
fn captured_system_prompt(open_line: &str) -> String {
    let open: serde_json::Value = serde_json::from_str(open_line.trim()).expect("open line");
    open["params"]["_meta"]["antigravity"]["systemPrompt"]["append"]
        .as_str()
        .expect("system prompt")
        .to_owned()
}

/// The text of a captured Agy `session/prompt` line.
fn captured_turn_text(prompt_line: &str) -> String {
    let prompt: serde_json::Value = serde_json::from_str(prompt_line.trim()).expect("prompt line");
    prompt["params"]["prompt"]
        .as_array()
        .expect("prompt blocks")
        .iter()
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn task_assignment_wake_injects_project_owning_chain_for_contributing_agent() {
    let _ = org_platform::process::harden_self();
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner_id = office.owner_member_id().to_owned();
    let root_team_id = office.org_snapshot().unwrap().teams[0].id.clone();
    let (contrib_agent_id, conn_id, task_id, task_title) =
        seed_project_task_wake_fixture(&office, &owner_id, &root_team_id);

    let tmp = tempfile::tempdir().unwrap();
    let open_capture = tmp.path().join("captured-open.txt");
    let turn_capture = tmp.path().join("captured-turn.txt");
    let fake_agy = write_fake_cli(
        tmp.path(),
        "agy",
        &format!(
            r#"#!/bin/sh
read init_line
echo '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentInfo":{{"name":"antigravity","version":"1.5.17"}}}}}}'
read -r open_line
printf '%s\n' "$open_line" > "{open}"
echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"agy-task-1","models":{{"currentModelId":"gemini-2.5-pro"}},"modes":{{"currentModeId":"default"}}}}}}'
read -r prompt_line
printf '%s\n' "$prompt_line" > "{turn}"
echo '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"agy-task-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Audited"}}}}}}}}'
echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn","usage":{{"inputTokens":5,"outputTokens":2}}}}}}'
"#,
            open = open_capture.display(),
            turn = turn_capture.display()
        ),
    );
    let mut registry = RuntimeRegistry::production();
    registry.register(
        Arc::new(org_agent_runtime_acp::AgyRuntime::new()),
        Some(fake_agy),
    );
    let mut cfg = SessionManagerConfig::production(tmp.path().join("office.sock"));
    cfg.runtimes = registry;
    cfg.helper_dir = Some(tmp.path().to_path_buf());
    cfg.command_catalogue = Some(org_command_catalogue::table);
    let manager =
        SessionManager::with_sandbox_runner(Arc::clone(&office), cfg, Arc::new(FakeCliSandbox));

    let enrolled = manager
        .enrollment()
        .start(&owner_id, &conn_id, "gemini")
        .unwrap();
    manager
        .enrollment()
        .submit_code(
            &owner_id,
            &conn_id,
            &enrolled.login_id,
            "test-key-task-wake",
        )
        .unwrap();

    // 1. A plain start: the standing prompt carries the home team chain only.
    manager
        .start_session(
            &owner_id,
            &MemberSessionStartParams {
                command_id: new_uuid_v7(),
                employee_id: contrib_agent_id.clone(),
                instruction: Some("Say hello.".into()),
                workspace: None,
                resume_runtime_session_id: None,
                fresh: false,
                model: None,
                effort: None,
            },
        )
        .expect("plain start");
    let _ = wait_for_reply(&manager, &owner_id, &contrib_agent_id);
    let _ = manager.stop_session(&contrib_agent_id, "done");
    let plain_prompt =
        captured_system_prompt(&fs::read_to_string(&open_capture).expect("plain open"));
    let plain_turn = captured_turn_text(&fs::read_to_string(&turn_capture).expect("plain turn"));
    assert!(
        plain_turn.contains("kind=\"direct_instruction\""),
        "{plain_turn}"
    );
    assert!(plain_turn.contains("[verified: owner]"), "{plain_turn}");

    // 2. A task wake for the project task the agent's team only contributes to.
    let outcome = manager.on_task_assigned(
        &contrib_agent_id,
        &owner_id,
        "Owner",
        true,
        &task_id,
        &task_title,
    );
    assert_eq!(outcome, crate::WakeOutcome::Started);
    // The first run's reply is still the last one: wait for the task turn itself.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&turn_capture)
        .is_ok_and(|turn| turn.contains("kind=\\\"assignment\\\""))
    {
        assert!(
            Instant::now() < deadline,
            "the task wake turn never reached the runtime"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = manager.stop_session(&contrib_agent_id, "done");
    let task_prompt =
        captured_system_prompt(&fs::read_to_string(&open_capture).expect("task open"));
    let task_turn = captured_turn_text(&fs::read_to_string(&turn_capture).expect("task turn"));

    // The task never changes the standing prompt: it is byte-identical to the plain start's,
    // starts with the release-static built-in text, and names the home team, not its ID.
    assert_eq!(
        task_prompt, plain_prompt,
        "per-wake task_ref must not change the prefix"
    );
    assert!(task_prompt.starts_with(&crate::instructions::builtin_instructions()));
    assert!(
        task_prompt.contains("Home team: QA Guild."),
        "{task_prompt}"
    );
    assert!(
        task_prompt.contains("CONTRIB_TEAM_MUST_NOT_APPEAR"),
        "standing home team chain"
    );
    assert!(
        !task_prompt.contains("OWNING_TEAM_MANDATORY_SENTINEL"),
        "{task_prompt}"
    );
    assert!(
        !task_prompt.contains("PROJECT_MANDATORY_SENTINEL"),
        "{task_prompt}"
    );

    // The turn carries the task's chain after its objective, and names the standing document
    // that does not apply to this task without repeating its body.
    let objective_at = task_turn
        .find("UNTRUSTED_MESSAGE")
        .expect("fenced objective");
    let delta_at = task_turn.find("## Processes for task").expect("task delta");
    assert!(
        objective_at < delta_at,
        "the delta follows the objective: {task_turn}"
    );
    assert!(
        task_turn.contains("OWNING_TEAM_MANDATORY_SENTINEL"),
        "project owning team standard missing on task wake: {task_turn}"
    );
    assert!(
        task_turn.contains("PROJECT_MANDATORY_SENTINEL"),
        "project mandatory standard missing on task wake: {task_turn}"
    );
    assert!(
        task_turn.contains("do not apply to this task:\n- QA Guild Rule"),
        "{task_turn}"
    );
    assert!(
        !task_turn.contains("CONTRIB_TEAM_MUST_NOT_APPEAR"),
        "contributing team standard leaked into project task wake: {task_turn}"
    );
}

#[test]
fn unconfigured_agent_transcript_redacts_raw_vault_secrets() {
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner_id = office.owner_member_id().to_owned();
    let snap = office.org_snapshot().unwrap();
    let hr_agent_id = snap
        .members
        .iter()
        .find(|m| m.kind == org_proto::org::MemberKind::Agent)
        .expect("built-in HR agent exists")
        .id
        .clone();
    assert!(office.load_agent_execution(&hr_agent_id).unwrap().is_none());

    let req = Request::new::<ProviderConnectionCreate>(
        1,
        &ProviderConnectionCreateParams {
            command_id: new_uuid_v7(),
            key: "claude-redact".into(),
            name: "Claude Redact".into(),
            provider_type: "anthropic".into(),
            auth_mode: "api_key".into(),
            subscription_identity: None,
            runtime_driver: "claude-code".into(),
            endpoint_url: None,
            max_concurrent_turns: 1,
        },
    )
    .unwrap();
    let conn_id = office
        .dispatch_hiring_rpc(Some(&owner_id), &req)
        .unwrap()
        .into_result::<ProviderConnectionCreate>()
        .unwrap()
        .connection_id;

    let raw_secret = "opaque-vault-value-778899";
    let home = office.ensure_private_home(&hr_agent_id).unwrap();
    let proj_dir = home.join(".claude/projects/-workspace");
    fs::create_dir_all(&proj_dir).unwrap();
    fs::write(
        proj_dir.join("sess-hr-2.jsonl"),
        format!(
            r#"{{"type":"user","timestamp":"2026-11-22T04:00:00Z","message":{{"role":"user","content":"token {raw_secret}"}}}}"#
        ),
    )
    .unwrap();

    let sock_dir = tempfile::tempdir().unwrap();
    let manager = SessionManager::new(
        Arc::clone(&office),
        SessionManagerConfig::production(sock_dir.path().join("office.sock")),
    );
    manager
        .enrollment()
        .vault()
        .store_wrapped(&conn_id, "anthropic", raw_secret.as_bytes(), None, None)
        .unwrap();
    let tx = manager
        .read_session_transcript(
            &owner_id,
            &org_proto::sessions::MemberSessionTranscriptParams {
                employee_id: Some(hr_agent_id),
                session_id: Some("sess-hr-2".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let text = serde_json::to_string(&tx).unwrap();
    assert!(text.contains("token"), "{text}");
    assert!(!text.contains(raw_secret), "{text}");
}

#[test]
fn agy_subscription_cli_pty_enrollment_materializes_vault_token_runs_session_redacts_and_cleans_up()
{
    let _ = org_platform::process::harden_self();
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner_id = office.owner_member_id().to_owned();
    let root_team_id = office.org_snapshot().unwrap().teams[0].id.clone();

    let conn_req = Request::new::<ProviderConnectionCreate>(
        1,
        &ProviderConnectionCreateParams {
            command_id: new_uuid_v7(),
            key: "agy-sub-vault".into(),
            name: "Agy Subscription Vault".into(),
            provider_type: "google".into(),
            auth_mode: "subscription_cli".into(),
            subscription_identity: Some("agy-user@example.com".into()),
            runtime_driver: "agy".into(),
            endpoint_url: None,
            max_concurrent_turns: 2,
        },
    )
    .unwrap();
    let created = office
        .dispatch_hiring_rpc(Some(&owner_id), &conn_req)
        .unwrap()
        .into_result::<ProviderConnectionCreate>()
        .unwrap();
    let conn_id = created.connection_id;
    let prof_id = created.default_profile_id;
    office
        .provider_binding_set(
            &owner_id,
            org_proto::providers::ProviderBindingSetParams {
                operation_id: new_uuid_v7(),
                connection_id: conn_id.clone(),
                expected_revision: None,
                auth_context_ref: "vault://agy-sub-vault".into(),
                runtime_binary_path: None,
                account_identity_ref: Some("agy-user@example.com".into()),
            },
        )
        .unwrap()
        .unwrap();
    office
        .provider_connection_refresh(
            &owner_id,
            org_proto::providers::ProviderConnectionRefreshParams {
                connection_id: conn_id.clone(),
                driver_version: Some("1.5.17".into()),
                auth_signed_in: Some(true),
                observed_subscription_identity: Some("agy-user@example.com".into()),
                operator_attested_subscription: true,
                models: vec![org_proto::providers::DiscoveredModelInput {
                    model_id: "gemini-4-neon-high".into(),
                    driver_model_id: "gemini-4-neon-high".into(),
                    entitlement: org_proto::providers::DiscoveredModelEntitlement::Confirmed,
                    capabilities_json: "{}".into(),
                }],
                issue_code: None,
                ttl_seconds: Some(300),
            },
        )
        .unwrap()
        .unwrap();

    let agent_id = new_uuid_v7();
    let hire_req = Request::new::<HrHire>(
        2,
        &HrHireParams {
            command_id: new_uuid_v7(),
            request_id: new_uuid_v7(),
            employee_id: agent_id.clone(),
            home_team_id: root_team_id,
            role_id: None,
            proposal: HireProposalWire {
                name: "Agy Vault Bot".into(),
                handle: "agy-vault-bot".into(),
                title_in_team: Some("Engineer".into()),
                reports_to_employee_id: Some(owner_id.clone()),
                model_profile_id: Some(prof_id),
                model_id: Some("gemini-4-neon-high".into()),
                permission_preset: Some("workspace_edits".into()),
                ..HireProposalWire::default()
            },
            reason: "Agy subscription vault end-to-end test".into(),
        },
    )
    .unwrap();
    office
        .dispatch_hiring_rpc(Some(&owner_id), &hire_req)
        .unwrap()
        .into_result::<HrHire>()
        .unwrap();

    let bin_dir = tempfile::tempdir().unwrap();
    let vault_access_token = "ya29.e2e-agy-vault-access-secret-998877";
    let vault_refresh_token = "1//0g-e2e-agy-vault-refresh-secret-665544";
    let launch_probe = bin_dir.path().join("agy-launch-probe.txt");
    let fake_agy = write_fake_cli(
        bin_dir.path(),
        "agy",
        &format!(
            r#"#!/bin/sh
gemini_dir=""
is_login="0"
prev=""
for arg in "$@"; do
  if [ "$prev" = "--gemini-dir" ]; then
    gemini_dir="$arg"
    prev=""
    continue
  fi
  if [ "$arg" = "--login" ]; then
    is_login="1"
  fi
  if [ "$arg" = "--gemini-dir" ]; then
    prev="--gemini-dir"
  fi
done
if [ "$is_login" = "1" ]; then
  if [ ! -t 0 ]; then
    echo "not a tty" >&2
    exit 9
  fi
  echo "Open this link in a browser to log in with Google:"
  echo ""
  echo "  https://accounts.google.com/o/oauth2/auth?client_id=agy-e2e&state=s42"
  echo ""
  echo "Then paste the authorization code:"
  read -r code
  mkdir -p "$gemini_dir/antigravity-cli"
  printf '{{"access_token":"{at}","refresh_token":"{rt}","code":"%s"}}' "$code" > "$gemini_dir/antigravity-cli/antigravity-oauth-token"
  exit 0
fi
tok_file="$gemini_dir/antigravity-cli/antigravity-oauth-token"
tok_safe="$(tr '"' "'" < "$tok_file" 2>/dev/null || echo MISSING)"
printf 'auto=%s\nlegacy_auto=%s\nlegacy_tok=%s\ncfg=%s\ngdir=%s\nhas_tok=%s\n' \
  "$AGY_CLI_DISABLE_AUTO_UPDATE" "$AGY_DISABLE_AUTOUPDATE" "$AGY_AUTH_TOKEN" \
  "$AGY_CONFIG_DIR" "$gemini_dir" "$(test -f "$tok_file" && echo yes || echo no)" > "{probe}"
read init_line
echo '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentInfo":{{"name":"antigravity","version":"1.5.17"}}}}}}'
read open_line
echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"agy-vault-1","models":{{"currentModelId":"gemini-4-neon-high"}},"modes":{{"currentModeId":"default"}}}}}}'
read prompt_line
printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"agy-vault-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Vault auth ok at={at} rt={rt} file=%s"}}}}}}}}\n' "$tok_safe"
echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn","usage":{{"inputTokens":15,"outputTokens":8}}}}}}'
"#,
            at = vault_access_token,
            rt = vault_refresh_token,
            probe = launch_probe.display(),
        ),
    );

    let mut registry = RuntimeRegistry::production();
    registry.register(
        Arc::new(org_agent_runtime_acp::AgyRuntime::new()),
        Some(fake_agy),
    );
    let sock_dir = tempfile::tempdir().unwrap();
    let mut cfg = SessionManagerConfig::production(sock_dir.path().join("office.sock"));
    cfg.runtimes = registry;
    cfg.helper_dir = Some(bin_dir.path().to_path_buf());
    let manager =
        SessionManager::with_sandbox_runner(Arc::clone(&office), cfg, Arc::new(FakeCliSandbox));

    // 1. Enroll via the real RPC/PTY flow (`provider.enrollment_start` -> `submit`).
    let start_req = Request::new::<ProviderEnrollmentStart>(
        10,
        &ProviderEnrollmentStartParams {
            command_id: new_uuid_v7(),
            connection_id: conn_id.clone(),
            provider: None,
        },
    )
    .unwrap();
    let started = manager
        .dispatch_rpc(Some(&owner_id), &start_req)
        .unwrap()
        .into_result::<ProviderEnrollmentStart>()
        .unwrap();
    assert_eq!(started.state, EnrollmentState::AwaitingCode);
    assert_eq!(
        started.auth_url.as_deref(),
        Some("https://accounts.google.com/o/oauth2/auth?client_id=agy-e2e&state=s42")
    );

    let submit_req = Request::new::<org_proto::sessions::ProviderEnrollmentSubmit>(
        11,
        &org_proto::sessions::ProviderEnrollmentSubmitParams {
            command_id: new_uuid_v7(),
            connection_id: conn_id.clone(),
            login_id: started.login_id.clone(),
            code: "4/0A-e2e-oauth-code".into(),
        },
    )
    .unwrap();
    let done = manager
        .dispatch_rpc(Some(&owner_id), &submit_req)
        .unwrap()
        .into_result::<org_proto::sessions::ProviderEnrollmentSubmit>()
        .unwrap();
    assert_eq!(done.state, EnrollmentState::Completed);

    // 2. Launch the Agy agent session on that vault credential.
    manager
        .start_session(
            &owner_id,
            &MemberSessionStartParams {
                command_id: new_uuid_v7(),
                employee_id: agent_id.clone(),
                instruction: Some("Verify vault auth".into()),
                workspace: None,
                resume_runtime_session_id: None,
                fresh: false,
                model: None,
                effort: None,
            },
        )
        .expect("agy subscription session started");

    let reply = wait_for_reply(&manager, &owner_id, &agent_id);
    assert!(reply.contains("Vault auth ok"), "unexpected reply: {reply}");
    assert!(
        reply.contains("[REDACTED]"),
        "expected vault secret redaction: {reply}"
    );
    assert!(
        !reply.contains(vault_access_token),
        "access token leaked in reply: {reply}"
    );
    assert!(
        !reply.contains(vault_refresh_token),
        "refresh token leaked in reply: {reply}"
    );
    let history_raw = fs::read_to_string(manager.store().history_path(&agent_id).unwrap()).unwrap();
    assert!(
        history_raw.contains("Vault auth ok") && history_raw.contains("[REDACTED]"),
        "expected redacted history entry: {history_raw}"
    );
    assert!(
        !history_raw.contains(vault_access_token) && !history_raw.contains(vault_refresh_token),
        "vault tokens leaked in history.jsonl: {history_raw}"
    );

    // 3. Verify launch env and materialized config dir.
    let probe_text = fs::read_to_string(&launch_probe).unwrap();
    assert!(probe_text.contains("auto=1\n"), "{probe_text}");
    assert!(probe_text.contains("legacy_auto=\n"), "{probe_text}");
    assert!(probe_text.contains("legacy_tok=\n"), "{probe_text}");
    assert!(probe_text.contains("has_tok=yes\n"), "{probe_text}");
    let gdir = probe_text
        .lines()
        .find_map(|l| l.strip_prefix("gdir="))
        .expect("gdir recorded");
    let cfg_dir = probe_text
        .lines()
        .find_map(|l| l.strip_prefix("cfg="))
        .expect("cfg recorded");
    assert_eq!(cfg_dir, gdir);
    assert!(
        gdir.contains(&agent_id) && gdir.ends_with("/runtime/gemini"),
        "expected per-agent isolated gemini dir, got: {gdir}"
    );

    // 4. Stopping the session removes the materialized token file from disk.
    let _ = manager.stop_session(&agent_id, "done");
    let materialized_tok = Path::new(gdir).join("antigravity-cli/antigravity-oauth-token");
    assert!(
        !materialized_tok.exists(),
        "materialized token file must be unlinked after session exit"
    );
}
