//! Conversation carry-over (`TASK-391`): export, import and the next session opening with it.

use org_proto::conversation::{
    ConversationExportResult, MemberConversationExport, MemberConversationExportParams,
    MemberConversationImport, MemberConversationImportParams,
};
use org_proto::{ApiError, ErrorCode, Outcome};

use super::*;

const FAKE_CLAUDE: &str = r#"#!/bin/sh
read init_line
echo '{"type":"control_response","response":{"subtype":"success","request_id":"host-1","response":{"agents":["ada-carry"],"current_permission_mode":"default","pid":1234,"version":"2.1.311"}}}'
read user_line
printf '%s\n' "$user_line" > "$(dirname "$0")/opening.log"
echo '{"type":"system","subtype":"init","session_id":"00000000-0000-0000-0000-000000000002","permissionMode":"default"}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
"#;

struct Fixture {
    office: Arc<Office>,
    manager: SessionManager,
    owner: String,
    agent: String,
    conn: String,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

fn fixture(transcript: &[String]) -> Fixture {
    fixture_with(transcript, FAKE_CLAUDE, None)
}

/// Claude, declaring another runtime's opening limit.
struct Limited(org_agent_runtime_claude::ClaudeRuntime, usize);

impl org_agent_runtime::AgentRuntime for Limited {
    fn id(&self) -> org_agent_runtime::RuntimeId {
        self.0.id()
    }
    fn binary_name(&self) -> &'static str {
        self.0.binary_name()
    }
    fn capabilities(&self) -> org_agent_runtime::Capabilities {
        self.0.capabilities()
    }
    fn plan_session(
        &self,
        spec: &org_agent_runtime::SessionSpec,
        ctx: &org_agent_runtime::LaunchContext,
    ) -> Result<
        (
            org_agent_runtime::LaunchPlan,
            Box<dyn org_agent_runtime::Session>,
        ),
        org_agent_runtime::PlanError,
    > {
        self.0.plan_session(spec, ctx)
    }
    fn plan_take_over(
        &self,
        spec: &org_agent_runtime::SessionSpec,
        ctx: &org_agent_runtime::LaunchContext,
        cols: u16,
        rows: u16,
    ) -> Result<org_agent_runtime::LaunchPlan, org_agent_runtime::PlanError> {
        self.0.plan_take_over(spec, ctx, cols, rows)
    }
    fn plan_probe(
        &self,
        probe: org_agent_runtime::Probe,
        ctx: &org_agent_runtime::ProbeContext,
    ) -> Option<org_agent_runtime::ProbeRun> {
        self.0.plan_probe(probe, ctx)
    }
    fn parse_probe(
        &self,
        probe: org_agent_runtime::Probe,
        out: &org_agent_runtime::ProbeOutput,
    ) -> org_agent_runtime::ProbeResult {
        self.0.parse_probe(probe, out)
    }
    fn aliases(&self) -> &'static [&'static str] {
        self.0.aliases()
    }
    fn host_profile(&self) -> org_agent_runtime::RuntimeHostProfile {
        self.0.host_profile()
    }
    fn auth_env_var(&self, subscription_cli: bool, secret: &str) -> Option<&'static str> {
        self.0.auth_env_var(subscription_cli, secret)
    }
    fn transcript_parser(&self) -> Option<&dyn org_agent_runtime::transcript::TranscriptParser> {
        self.0.transcript_parser()
    }
    fn max_opening_bytes(&self) -> Option<usize> {
        Some(self.1)
    }
}

fn fixture_with(transcript: &[String], script: &str, max_opening: Option<usize>) -> Fixture {
    let _ = org_platform::process::harden_self();
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root_team = office.org_snapshot().unwrap().teams[0].id.clone();
    let (agent, conn) = hire_agent_with_runtime(
        &office,
        &owner,
        &root_team,
        "anthropic",
        "claude",
        "ada-carry",
        "claude-sonnet-4-6",
    );
    let projects = office
        .ensure_private_home(&agent)
        .unwrap()
        .join(".claude/projects/-workspace");
    fs::create_dir_all(&projects).unwrap();
    fs::write(projects.join("sess-old.jsonl"), transcript.join("\n")).unwrap();
    let bin_dir = tempfile::tempdir().unwrap();
    let fake_claude = write_fake_cli(bin_dir.path(), "claude", script);
    let mut registry = RuntimeRegistry::production();
    let claude = org_agent_runtime_claude::ClaudeRuntime::new();
    let runtime: Arc<dyn org_agent_runtime::AgentRuntime> = match max_opening {
        Some(max) => Arc::new(Limited(claude, max)),
        None => Arc::new(claude),
    };
    registry.register(runtime, Some(fake_claude));
    let sock_dir = tempfile::tempdir().unwrap();
    let mut cfg = SessionManagerConfig::production(sock_dir.path().join("office.sock"));
    cfg.runtimes = registry;
    cfg.helper_dir = Some(bin_dir.path().to_path_buf());
    let manager = SessionManager::new(Arc::clone(&office), cfg);
    Fixture {
        office,
        manager,
        owner,
        agent,
        conn,
        _dirs: (bin_dir, sock_dir),
    }
}

fn user(text: &str) -> String {
    serde_json::json!({"type": "user", "message": {"role": "user", "content": text}}).to_string()
}

fn assistant(blocks: serde_json::Value) -> String {
    serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": blocks}})
        .to_string()
}

fn call<C: org_proto::Call>(
    f: &Fixture,
    caller: &str,
    params: &C::Params,
) -> Result<C::Result, ApiError> {
    let request = Request::new::<C>(1, params).unwrap();
    match f
        .manager
        .dispatch_rpc(Some(caller), &request)
        .unwrap()
        .outcome
    {
        Outcome::Result(v) => Ok(serde_json::from_value(v).unwrap()),
        Outcome::Error(e) => Err(e),
    }
}

fn export(f: &Fixture) -> ConversationExportResult {
    let result = call::<MemberConversationExport>(
        f,
        &f.owner,
        &MemberConversationExportParams {
            employee_id: f.agent.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.next_offset, None, "a small document is one part");
    result
}

fn import(f: &Fixture, caller: &str, doc: &ConversationExportResult) -> Result<(), ApiError> {
    call::<MemberConversationImport>(
        f,
        caller,
        &MemberConversationImportParams {
            command_id: new_uuid_v7(),
            employee_id: f.agent.clone(),
            offset: 0,
            part: doc.part.clone(),
            digest: Some(doc.digest.clone()),
        },
    )
    .map(|_| ())
}

fn start(f: &Fixture, text: &str) -> String {
    f.manager
        .start_session(
            &f.owner,
            &MemberSessionStartParams {
                command_id: new_uuid_v7(),
                employee_id: f.agent.clone(),
                instruction: Some(text.into()),
                workspace: None,
                resume_runtime_session_id: None,
                fresh: false,
                model: None,
                effort: None,
            },
        )
        .expect("session started");
    // The pump deletes the carry-over once the opening turn completes successfully.
    let deadline = Instant::now() + Duration::from_secs(10);
    while f.manager.store().carryover().has_carryover(&f.agent) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    // What the runtime was sent as the session's first turn.
    let opening = f._dirs.0.path().join("opening.log");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&opening).is_ok_and(|t| t.contains(text)) && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let objective = fs::read_to_string(&opening).unwrap_or_default();
    let _ = fs::remove_file(&opening);
    let _ = f.manager.stop_session(&f.agent, "next");
    objective
}

#[test]
fn imported_conversation_opens_the_next_fresh_session_once_and_only_managers_import() {
    let f = fixture(&[
        user("turn before compaction"),
        user("This session is being continued from a previous conversation. Summary: ship carry-over."),
        assistant(serde_json::json!([{"type": "text", "text": "later assistant turn"}])),
        user("later user turn"),
    ]);
    let doc = export(&f);

    let stranger = add_person(&f.office, &f.owner, "Mallory");
    let refused = import(&f, &stranger, &doc).unwrap_err();
    assert_eq!(refused.code, org_proto::ErrorCode::NotAuthorized);
    import(&f, &f.owner, &doc).unwrap();

    let first = start(&f, "hello");
    for kept in [
        "ship carry-over",
        "later assistant turn",
        "later user turn",
        "hello",
    ] {
        assert!(first.contains(kept), "missing {kept}: {first}");
    }
    assert!(first.contains("kind=\"previous_conversation\""), "{first}");
    assert!(!first.contains("turn before compaction"), "{first}");
    assert!(!f.manager.store().carryover().has_carryover(&f.agent));

    let second = start(&f, "again");
    assert!(!second.contains("ship carry-over"), "{second}");
}

#[test]
fn export_drops_thinking_and_tools_and_redacts_known_and_vault_secrets() {
    let vault_secret = "opaque-vault-value-391391";
    let github = format!("ghp_{}", "CARRYOVERTOKEN0042abcd");
    let f = fixture(&[
        user(&format!("use {github} and {vault_secret}")),
        assistant(serde_json::json!([
            {"type": "thinking", "thinking": "private reasoning 0042"},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "tool-call-0042"}},
            {"type": "text", "text": "visible answer"},
        ])),
    ]);
    f.manager
        .enrollment()
        .vault()
        .store_wrapped(&f.conn, "anthropic", vault_secret.as_bytes(), None, None)
        .unwrap();
    let doc = export(&f).part;
    assert!(doc.contains("visible answer"), "{doc}");
    for leaked in [
        &github,
        vault_secret,
        "private reasoning 0042",
        "tool-call-0042",
    ] {
        assert!(!doc.contains(leaked), "leaked {leaked}: {doc}");
    }
}

#[test]
fn conversation_export_is_owner_or_self_only() {
    let f = fixture(&[user("carryover fixture")]);
    let person = add_person(&f.office, &f.owner, "Bob");
    let params = MemberConversationExportParams {
        employee_id: f.agent.clone(),
        ..Default::default()
    };
    assert!(call::<MemberConversationExport>(&f, &f.owner, &params).is_ok());
    assert!(call::<MemberConversationExport>(&f, &f.agent, &params).is_ok());
    assert_eq!(
        call::<MemberConversationExport>(&f, &person, &params)
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized
    );
}

fn set_agent_paused(f: &Fixture, paused: bool) {
    let expected_version = f
        .office
        .load_employee(&f.agent)
        .unwrap()
        .unwrap()
        .meta
        .revision;
    let req = Request::new::<org_proto::hiring::AgentSetStatus>(
        1,
        &org_proto::hiring::AgentSetStatusParams {
            command_id: new_uuid_v7(),
            member_id: f.agent.clone(),
            expected_version,
            paused,
        },
    )
    .unwrap();
    let resp = f.office.dispatch_hiring_rpc(Some(&f.owner), &req).unwrap();
    assert!(
        matches!(resp.outcome, Outcome::Result(_)),
        "agent.set_status failed: {resp:?}"
    );
    if paused {
        let _ = f.manager.stop_session(&f.agent, "agent paused");
    } else {
        f.manager.on_agent_resumed(&f.agent);
    }
}

fn dm_wake(f: &Fixture, body: &str) -> crate::wake::PendingWakeItem {
    let msg_id = new_uuid_v7();
    crate::wake::PendingWakeItem {
        item_id: format!("msg:{msg_id}:{}", f.agent),
        kind: crate::wake::WakeKind::DirectMessage,
        sender_id: f.owner.clone(),
        sender_name: "Owner".into(),
        sender_handle: Some("owner".into()),
        sender_relation: None,
        sender_is_person: true,
        conversation_id: Some(new_uuid_v7()),
        audience: None,
        source_id: msg_id,
        summary: body.to_owned(),
        attachment_ids: Vec::new(),
        session_affinity: None,
        enqueued_at_ms: crate::credentials::now_ms(),
        model_override: None,
        effort_override: None,
    }
}

#[test]
fn dm_to_just_resumed_agent_starts_turn_and_consumes_pending_carryover() {
    let f = fixture(&[
        user("previous work summary"),
        assistant(serde_json::json!([{"type": "text", "text": "carried context"}])),
    ]);
    let doc = export(&f);

    // Pause -> import carry-over -> resume -> DM sent after resume (`TASK-333.90` AC #1).
    set_agent_paused(&f, true);
    import(&f, &f.owner, &doc).unwrap();
    assert!(f.manager.store().carryover().has_carryover(&f.agent));
    set_agent_paused(&f, false);

    let outcome = f
        .manager
        .enqueue_wake(&f.agent, dm_wake(&f, "please check task status"));
    assert_eq!(outcome, crate::wake::WakeOutcome::Started);

    let deadline = Instant::now() + Duration::from_secs(10);
    while f.manager.store().carryover().has_carryover(&f.agent) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!f.manager.store().carryover().has_carryover(&f.agent));
    let opening = f._dirs.0.path().join("opening.log");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&opening).is_ok_and(|t| t.contains("please check task status"))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let delivered = fs::read_to_string(&opening).unwrap_or_default();
    assert!(delivered.contains("carried context"), "{delivered}");
    assert!(
        delivered.contains("please check task status"),
        "{delivered}"
    );
    let _ = f.manager.stop_session(&f.agent, "done");
}

#[test]
fn dm_arriving_while_paused_starts_turn_with_carryover_on_resume() {
    let f = fixture(&[
        user("previous work summary"),
        assistant(serde_json::json!([{"type": "text", "text": "held carry-over"}])),
    ]);
    let doc = export(&f);

    set_agent_paused(&f, true);
    let held = f
        .manager
        .enqueue_wake(&f.agent, dm_wake(&f, "wake once resumed"));
    assert_eq!(
        held,
        crate::wake::WakeOutcome::Queued {
            reason: crate::wake::WakeHoldReason::Paused
        }
    );
    import(&f, &f.owner, &doc).unwrap();
    set_agent_paused(&f, false);

    let deadline = Instant::now() + Duration::from_secs(10);
    while f.manager.store().carryover().has_carryover(&f.agent) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!f.manager.store().carryover().has_carryover(&f.agent));
    let opening = f._dirs.0.path().join("opening.log");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&opening).is_ok_and(|t| t.contains("wake once resumed"))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let delivered = fs::read_to_string(&opening).unwrap_or_default();
    assert!(delivered.contains("held carry-over"), "{delivered}");
    assert!(delivered.contains("wake once resumed"), "{delivered}");
    let _ = f.manager.stop_session(&f.agent, "done");
}

#[test]
fn pending_carryover_recycles_live_warm_handle_at_turn_end_and_consumes_carryover() {
    const WARM_CLAUDE: &str = r#"#!/bin/sh
dir=$(dirname "$0")
read init_line
echo '{"type":"control_response","response":{"subtype":"success","request_id":"host-1","response":{"agents":["ada-carry"],"current_permission_mode":"default","pid":1234,"version":"2.1.311"}}}'
while read user_line; do
  printf '%s\n' "$user_line" >> "$dir/opening.log"
  echo '{"type":"system","subtype":"init","session_id":"00000000-0000-0000-0000-000000000002","permissionMode":"default"}'
  echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
done
"#;
    let _ = org_platform::process::harden_self();
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root_team = office.org_snapshot().unwrap().teams[0].id.clone();
    let (agent, _conn) = hire_agent_with_runtime(
        &office,
        &owner,
        &root_team,
        "anthropic",
        "claude",
        "ada-carry",
        "claude-sonnet-4-6",
    );
    let projects = office
        .ensure_private_home(&agent)
        .unwrap()
        .join(".claude/projects/-workspace");
    fs::create_dir_all(&projects).unwrap();
    fs::write(
        projects.join("sess-old.jsonl"),
        [
            user("prior work"),
            assistant(serde_json::json!([{"type": "text", "text": "warm-recycle carry-over"}])),
        ]
        .join("\n"),
    )
    .unwrap();
    let bin_dir = tempfile::tempdir().unwrap();
    let fake_claude = write_fake_cli(bin_dir.path(), "claude", WARM_CLAUDE);
    let mut registry = RuntimeRegistry::production();
    registry.register(
        Arc::new(org_agent_runtime_claude::ClaudeRuntime::new()),
        Some(fake_claude),
    );
    let sock_dir = tempfile::tempdir().unwrap();
    let mut cfg = SessionManagerConfig::production(sock_dir.path().join("office.sock"));
    cfg.runtimes = registry;
    cfg.helper_dir = Some(bin_dir.path().to_path_buf());
    let manager = Arc::new(SessionManager::new(Arc::clone(&office), cfg));
    SessionManager::attach_self(&manager);

    let export_req = Request::new::<MemberConversationExport>(
        1,
        &MemberConversationExportParams {
            employee_id: agent.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    let doc: ConversationExportResult = match manager
        .dispatch_rpc(Some(&owner), &export_req)
        .unwrap()
        .outcome
    {
        Outcome::Result(v) => serde_json::from_value(v).unwrap(),
        Outcome::Error(e) => panic!("export failed: {e:?}"),
    };

    // Start Turn 1 so a live warm handle exists, wait for it to reach idle, import carry-over,
    // and then invoke turn-end wake drain to recycle the live warm handle into a fresh session.
    let wake1 = crate::wake::PendingWakeItem {
        item_id: new_uuid_v7(),
        kind: crate::wake::WakeKind::DirectMessage,
        sender_id: owner.clone(),
        sender_name: "Owner".into(),
        sender_handle: Some("owner".into()),
        sender_relation: Some("owner".into()),
        sender_is_person: true,
        conversation_id: Some("dm-warm-1".into()),
        audience: None,
        source_id: new_uuid_v7(),
        summary: "turn one".into(),
        attachment_ids: Vec::new(),
        session_affinity: None,
        enqueued_at_ms: crate::credentials::now_ms(),
        model_override: None,
        effort_override: None,
    };
    assert_eq!(
        manager.enqueue_wake(&agent, wake1),
        crate::wake::WakeOutcome::Started
    );
    // Wait for Turn 1 to finish while the warm handle stays alive and idle.
    let idle_deadline = Instant::now() + Duration::from_secs(10);
    while manager
        .inspect_session(&owner, Some(&agent))
        .is_ok_and(|res| res.session.state != SessionState::Idle)
        && Instant::now() < idle_deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        manager
            .inspect_session(&owner, Some(&agent))
            .unwrap()
            .session
            .state,
        SessionState::Idle,
        "turn 1 should finish leaving a live warm handle"
    );
    let import_req = Request::new::<MemberConversationImport>(
        2,
        &MemberConversationImportParams {
            command_id: new_uuid_v7(),
            employee_id: agent.clone(),
            offset: 0,
            part: doc.part,
            digest: Some(doc.digest),
        },
    )
    .unwrap();
    let import_outcome = manager.dispatch_rpc(Some(&owner), &import_req).unwrap();
    assert!(
        matches!(import_outcome.outcome, Outcome::Result(_)),
        "import while warm handle is idle failed: {:?}",
        import_outcome.outcome
    );
    let wake2 = crate::wake::PendingWakeItem {
        item_id: new_uuid_v7(),
        kind: crate::wake::WakeKind::DirectMessage,
        sender_id: owner.clone(),
        sender_name: "Owner".into(),
        sender_handle: Some("owner".into()),
        sender_relation: Some("owner".into()),
        sender_is_person: true,
        conversation_id: Some("dm-warm-2".into()),
        audience: None,
        source_id: new_uuid_v7(),
        summary: "turn two after carryover".into(),
        attachment_ids: Vec::new(),
        session_affinity: None,
        enqueued_at_ms: crate::credentials::now_ms(),
        model_override: None,
        effort_override: None,
    };
    let mut queue = crate::wake::PendingWakeQueueRecord::empty(&agent);
    queue.push_dedup(wake2);
    manager
        .store()
        .write_pending_wakes_redacted(&queue, &[])
        .unwrap();
    assert!(crate::lifecycle::drain_pending_wakes_into_live_pump_for_test(&manager, &agent));

    // Wait for the warm handle to recycle and the fresh session to consume the carry-over.
    let deadline = Instant::now() + Duration::from_secs(10);
    while manager.store().carryover().has_carryover(&agent) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!manager.store().carryover().has_carryover(&agent));
    let history = fs::read_to_string(manager.store().history_path(&agent).unwrap()).unwrap();
    assert!(
        history.contains("\"reason\":\"carryover_pending\""),
        "expected carryover_pending recycle stop in history: {history}"
    );
    let opening = bin_dir.path().join("opening.log");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&opening).is_ok_and(|t| t.contains("turn two after carryover"))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let delivered = fs::read_to_string(&opening).unwrap_or_default();
    assert!(delivered.contains("warm-recycle carry-over"), "{delivered}");
    assert!(
        delivered.contains("turn two after carryover"),
        "{delivered}"
    );
    let _ = manager.stop_session(&agent, "done");
}

fn add_person(office: &Office, owner: &str, name: &str) -> String {
    use org_office::rules::OrgCommand;
    use org_proto::org::MemberAddPersonParams;

    let team = office.org_snapshot().unwrap().teams[0].id.clone();
    office
        .submit_org(
            owner,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: new_uuid_v7(),
                name: name.to_owned(),
                handle: Some(name.to_lowercase()),
                home_team_id: Some(team),
                contact: None,
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap()
}

#[test]
fn a_delivered_carryover_is_cleared_exactly_once_and_a_newer_import_survives() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let store = crate::recovery::SessionStore::new(dir.path(), "office-1");
    let record = |document: &str| crate::recovery::ContextProjectionRecord {
        employee_id: "emp-1".into(),
        imported_by_name: "Owner".into(),
        imported_by_handle: None,
        imported_by_relation: "owner".into(),
        imported_at: "2026-12-03T00:00:00Z".into(),
        packet: org_agent_runtime::carryover::ContextProjectionPacket::from_manual_document(
            document.into(),
            &org_context_projection::sha256_hex,
        ),
    };
    store.carryover().write_carryover(&record("first")).unwrap();
    let (_, delivered, _) = store
        .carryover()
        .pending_carryover("emp-1")
        .unwrap()
        .unwrap();

    // An import committed after the start read the record is not cleared by that delivery.
    store
        .carryover()
        .write_carryover(&record("second"))
        .unwrap();
    store
        .carryover()
        .clear_delivered_carryover("emp-1", &delivered);
    let (kept, second, _) = store
        .carryover()
        .pending_carryover("emp-1")
        .unwrap()
        .unwrap();
    assert_eq!(kept.packet.render_document(), "second");

    // A delete that fails is never delivered again, and is deleted on the next look.
    let emp_dir = store.employee_dir("emp-1").unwrap();
    fs::set_permissions(&emp_dir, fs::Permissions::from_mode(0o500)).unwrap();
    store
        .carryover()
        .clear_delivered_carryover("emp-1", &second);
    assert!(!store.carryover().has_carryover("emp-1"));
    assert!(store
        .carryover()
        .pending_carryover("emp-1")
        .unwrap()
        .is_none());
    fs::set_permissions(&emp_dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(store
        .carryover()
        .pending_carryover("emp-1")
        .unwrap()
        .is_none());
    assert!(!store.carryover().carryover_path("emp-1").unwrap().exists());
}

#[test]
fn exporting_a_busy_agent_pages_one_snapshot() {
    // Over the 1 MiB wire frame, so the export spans many parts.
    let turns: Vec<String> = (0..12)
        .map(|i| user(&format!("turn-{i:02} {}", "y".repeat(100 * 1024))))
        .collect();
    let f = fixture(&turns);
    let page = |offset: u64, digest: Option<String>| {
        call::<MemberConversationExport>(
            &f,
            &f.owner,
            &MemberConversationExportParams {
                employee_id: f.agent.clone(),
                offset: Some(offset),
                digest,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let first = page(0, None);
    // A second reader starts while the same transcript is still unchanged.
    let second = page(0, None);
    assert_eq!(second.digest, first.digest);
    let second_offset = second.next_offset.unwrap();
    let second_page = page(second_offset, Some(second.digest.clone()));
    let mut final_page = None;
    let mut document = first.part.clone();
    let mut next = first.next_offset;
    // The agent keeps writing its transcript while the export is paged.
    let transcript = f
        .office
        .ensure_private_home(&f.agent)
        .unwrap()
        .join(".claude/projects/-workspace/sess-old.jsonl");
    while let Some(offset) = next {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&transcript)
            .unwrap();
        std::io::Write::write_all(
            &mut file,
            format!("\n{}", user("written meanwhile")).as_bytes(),
        )
        .unwrap();
        let part = page(offset, Some(first.digest.clone()));
        assert_eq!(part.digest, first.digest);
        document.push_str(&part.part);
        next = part.next_offset;
        if next.is_none() {
            final_page = Some((offset, part.part));
        }
    }
    let (final_offset, final_text) = final_page.unwrap();
    // A lost final answer may be retried; the second reader may still be paging.
    let retry = page(final_offset, Some(first.digest.clone()));
    assert_eq!(retry.part, final_text);
    assert!(retry.next_offset.is_none());
    let mut second_document = second.part;
    second_document.push_str(&second_page.part);
    let mut second_next = second_page.next_offset;
    while let Some(offset) = second_next {
        let part = page(offset, Some(second.digest.clone()));
        second_document.push_str(&part.part);
        second_next = part.next_offset;
    }
    assert_eq!(second_document, document);
    assert!(document.len() > 1024 * 1024);
    assert_eq!(crate::sha256_hex(document.as_bytes()), first.digest);
    assert!(!document.contains("written meanwhile"));
}

#[test]
fn a_large_carryover_arrives_as_ordered_parts_once_and_resumes_after_a_restart() {
    use org_agent_runtime::AgentRuntime as _;

    let agy_limit = org_agent_runtime_acp::AgyRuntime::new()
        .max_opening_bytes()
        .unwrap();
    let log = tempfile::tempdir().unwrap();
    let received = log.path().join("turns");
    // Answers every turn, logging each input line.
    let script = format!(
        r#"#!/bin/sh
read init_line
echo '{{"type":"control_response","response":{{"subtype":"success","request_id":"host-1","response":{{"agents":["ada-carry"],"current_permission_mode":"default","pid":1234,"version":"2.1.311"}}}}}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '{0}'
  echo '{{"type":"system","subtype":"init","session_id":"00000000-0000-0000-0000-000000000002","permissionMode":"default"}}'
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"OK"}}'
done
"#,
        received.display()
    );
    let f = fixture_with(&[user("unused")], &script, Some(agy_limit));
    let document = |tag: &str| {
        let mut doc = format!("### summary\n{tag}-summary");
        for i in 0..12 {
            doc.push_str(&format!(
                "\n\n### user\n{tag}-turn-{i:02} {}",
                "z".repeat(50 * 1024)
            ));
        }
        doc
    };
    let record = |doc: String| crate::recovery::ContextProjectionRecord {
        employee_id: f.agent.clone(),
        imported_by_name: "Owner".into(),
        imported_by_handle: None,
        imported_by_relation: "owner".into(),
        imported_at: "2026-12-03T00:00:00Z".into(),
        packet: org_agent_runtime::carryover::ContextProjectionPacket::from_manual_document(
            doc,
            &org_context_projection::sha256_hex,
        ),
    };
    // Starts a session and waits until the runtime has read the turn carrying `text`.
    let run = |text: &str| {
        f.manager
            .start_session(
                &f.owner,
                &MemberSessionStartParams {
                    command_id: new_uuid_v7(),
                    employee_id: f.agent.clone(),
                    instruction: Some(text.into()),
                    workspace: None,
                    resume_runtime_session_id: None,
                    fresh: false,
                    model: None,
                    effort: None,
                },
            )
            .expect("session started");
        let deadline = Instant::now() + Duration::from_secs(30);
        while f.manager.store().carryover().has_carryover(&f.agent)
            || !fs::read_to_string(&received).is_ok_and(|t| t.contains(text))
        {
            assert!(
                Instant::now() < deadline,
                "{text} never arrived: {:?}",
                fs::read_to_string(&received)
                    .map(|t| t.lines().map(|l| l.len()).collect::<Vec<_>>())
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = f.manager.stop_session(&f.agent, "next");
    };
    let turns = || -> Vec<String> {
        let all = fs::read_to_string(&received).unwrap_or_default();
        let _ = fs::remove_file(&received);
        all.lines().map(str::to_owned).collect()
    };

    let first = document("a");
    assert!(first.len() > 600 * 1024);
    f.manager
        .store()
        .carryover()
        .write_carryover(&record(first))
        .unwrap();
    run("final-instruction-391");
    let sent = turns();
    let n = sent.len();
    assert!(n >= 5, "{n} turns");
    for (i, turn) in sent.iter().enumerate() {
        assert!(turn.contains(&format!("part {} of {n}", i + 1)), "turn {i}");
        assert!(
            turn.len() <= 2 * agy_limit,
            "turn {i} is {} bytes",
            turn.len()
        );
    }
    assert!(sent[0].contains("a-summary"));
    assert!(sent[..n - 1]
        .iter()
        .all(|t| t.contains("Reply only OK until the last part")));
    assert!(sent[n - 1].contains("Context complete; continue."));
    assert_eq!(sent.concat().matches("final-instruction-391").count(), 1);
    let order: Vec<usize> = (0..12)
        .map(|i| {
            sent.iter()
                .position(|t| t.contains(&format!("a-turn-{i:02}")))
                .unwrap()
        })
        .collect();
    assert!(order.windows(2).all(|w| w[0] <= w[1]));
    assert!(!f.manager.store().carryover().has_carryover(&f.agent));

    // A restart after two parts: the progress on disk, read by a fresh store, resumes the next.
    let second = document("b");
    let resume_at = second.find("### user\nb-turn-04").unwrap();
    f.manager
        .store()
        .carryover()
        .write_carryover(&record(second.clone()))
        .unwrap();
    let (_, digest, _) = f
        .manager
        .store()
        .carryover()
        .pending_carryover(&f.agent)
        .unwrap()
        .unwrap();
    crate::recovery::SessionStore::new(f.office.durable_root(), &f.office.info().office_id)
        .carryover()
        .advance_carryover(
            &f.agent,
            &digest,
            crate::recovery::CarryoverProgress {
                parts: 2,
                bytes: resume_at as u64,
            },
        );
    run("after-restart");
    let sent = turns();
    assert!(sent[0].contains("part 3 of"), "{}", &sent[0][..200]);
    assert!(sent[0].contains("b-turn-04") && !sent.concat().contains("b-turn-03"));
    assert!(sent.last().unwrap().contains("after-restart"));
}

#[test]
fn carryover_delivery_sizes_parts_without_objective_and_clears_exhausted_progress() {
    use org_agent_runtime::AgentRuntime as _;

    let agy_limit = org_agent_runtime_acp::AgyRuntime::new()
        .max_opening_bytes()
        .unwrap();
    let mut doc = String::from("### summary\nsizing-summary");
    for i in 0..12 {
        doc.push_str(&format!(
            "\n\n### user\nsizing-turn-{i:02} {}",
            "z".repeat(50 * 1024)
        ));
    }
    let make_record = |document: String| crate::recovery::ContextProjectionRecord {
        employee_id: "emp-1".into(),
        imported_by_name: "Owner".into(),
        imported_by_handle: None,
        imported_by_relation: "owner".into(),
        imported_at: "2026-12-03T00:00:00Z".into(),
        packet: org_agent_runtime::carryover::ContextProjectionPacket::from_manual_document(
            document,
            &org_context_projection::sha256_hex,
        ),
    };

    // An objective larger than max_opening_bytes must never saturate part size to 0/4 bytes;
    // carryover parts stay bounded by frame overhead and the launch turn is left to queue next.
    let huge_objective = "O".repeat(agy_limit + 16 * 1024);
    let atts = vec!["att-huge".to_owned()];
    let (delivery, folded) = org_context_projection::delivery::carryover_delivery(
        make_record(doc.clone()),
        crate::sha256_hex(doc.as_bytes()),
        crate::recovery::CarryoverProgress::default(),
        &huge_objective,
        &atts,
        Some("T-HUGE"),
        Some(agy_limit),
    )
    .expect("carryover parts planned");
    assert!(!folded, "oversized objective must queue after carryover");
    assert!(
        (5..=10).contains(&delivery.parts.len()),
        "expected ~6 parts, got {}",
        delivery.parts.len()
    );
    for (idx, part) in delivery.parts.iter().enumerate() {
        assert!(
            part.text.len() <= agy_limit,
            "part {idx} exceeded limit: {} > {agy_limit}",
            part.text.len()
        );
        assert!(part.objective.is_empty());
        assert!(part.attachment_ids.is_empty());
        assert_eq!(part.task_id, None);
    }

    // A small objective + attachments + task_ref folds cleanly onto the last part only.
    let (delivery, folded) = org_context_projection::delivery::carryover_delivery(
        make_record(doc.clone()),
        crate::sha256_hex(doc.as_bytes()),
        crate::recovery::CarryoverProgress::default(),
        "small-objective",
        &atts,
        Some("T-SMALL"),
        Some(agy_limit),
    )
    .expect("carryover parts planned");
    assert!(folded, "small launch turn should fold onto last part");
    let last_idx = delivery.parts.len() - 1;
    for (idx, part) in delivery.parts.iter().enumerate() {
        assert!(part.text.len() <= agy_limit);
        if idx < last_idx {
            assert!(part.objective.is_empty());
            assert!(part.attachment_ids.is_empty());
            assert_eq!(part.task_id, None);
        } else {
            assert!(part.text.contains("small-objective"));
            assert_eq!(part.objective, "small-objective");
            assert_eq!(part.attachment_ids, atts);
            assert_eq!(part.task_id.as_deref(), Some("T-SMALL"));
        }
    }

    // Exhausted progress (bytes == document.len()) returns None and clears carryover on disk.
    let exhausted = crate::recovery::CarryoverProgress {
        parts: 6,
        bytes: doc.len() as u64,
    };
    assert!(org_context_projection::delivery::carryover_delivery(
        make_record(doc.clone()),
        crate::sha256_hex(doc.as_bytes()),
        exhausted,
        "after-done",
        &[],
        None,
        Some(agy_limit),
    )
    .is_none());

    let dir = tempfile::tempdir().unwrap();
    let store = crate::recovery::SessionStore::new(dir.path(), "office-1");
    let rec = make_record(doc.clone());
    store.carryover().write_carryover(&rec).unwrap();
    let (_, digest, _) = store
        .carryover()
        .pending_carryover("emp-1")
        .unwrap()
        .unwrap();
    store
        .carryover()
        .advance_carryover("emp-1", &digest, exhausted);
    assert!(store
        .carryover()
        .pending_carryover("emp-1")
        .unwrap()
        .is_none());
    assert!(!store.carryover().has_carryover("emp-1"));
    assert!(!store.carryover().carryover_path("emp-1").unwrap().exists());
}

struct RecordingAttachmentResolver {
    resolved: Arc<std::sync::Mutex<Vec<String>>>,
}

impl crate::turn_attachments::TurnAttachmentResolver for RecordingAttachmentResolver {
    fn resolve_for_turn(
        &self,
        _employee_id: &str,
        _delivery_scope: &crate::turn_attachments::TurnDeliveryScope,
        attachment_id: &str,
        _remaining_staging_budget: u64,
    ) -> Result<
        Result<crate::turn_attachments::TurnDeliveryAttachment, ApiError>,
        crate::turn_attachments::TurnAttachmentResolveError,
    > {
        self.resolved.lock().unwrap().push(attachment_id.to_owned());
        Ok(Ok(
            crate::turn_attachments::TurnDeliveryAttachment::Document {
                record: crate::turn_attachments::TurnAttachmentMeta {
                    id: attachment_id.to_owned(),
                    filename: format!("{attachment_id}.txt"),
                    title: "Carryover attachment".to_owned(),
                    mime_type: "text/plain".to_owned(),
                    byte_count: 28,
                    description: None,
                    page_count: None,
                },
                bytes: Some(b"carryover attachment payload".to_vec()),
            },
        ))
    }
}

#[test]
fn carryover_launch_preserves_attachments_and_task_ref_folded_and_queued() {
    use org_agent_runtime::AgentRuntime as _;
    use org_proto::tasks::TaskRunState;

    let agy_limit = org_agent_runtime_acp::AgyRuntime::new()
        .max_opening_bytes()
        .unwrap();
    let log = tempfile::tempdir().unwrap();
    let received = log.path().join("turns");
    let gate = log.path().join("gate");
    // Logs each input line; pauses on `gate` when a turn carries `T-HOLD` so the test can
    // observe `st.serving_task` while the turn is running.
    let script = format!(
        r#"#!/bin/sh
read init_line
echo '{{"type":"control_response","response":{{"subtype":"success","request_id":"host-1","response":{{"agents":["ada-carry"],"current_permission_mode":"default","pid":1234,"version":"2.1.311"}}}}}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '{0}'
  case "$line" in
    *T-HOLD*)
      while [ ! -f '{1}' ]; do
        sleep 0.02
      done
      ;;
  esac
  echo '{{"type":"system","subtype":"init","session_id":"00000000-0000-0000-0000-000000000002","permissionMode":"default"}}'
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"OK"}}'
done
"#,
        received.display(),
        gate.display()
    );

    let _ = org_platform::process::harden_self();
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root_team = office.org_snapshot().unwrap().teams[0].id.clone();
    let (agent, _conn) = hire_agent_with_runtime(
        &office,
        &owner,
        &root_team,
        "anthropic",
        "claude",
        "ada-carry",
        "claude-sonnet-4-6",
    );
    let bin_dir = tempfile::tempdir().unwrap();
    let fake_claude = write_fake_cli(bin_dir.path(), "claude", &script);
    let mut registry = RuntimeRegistry::production();
    let claude = org_agent_runtime_claude::ClaudeRuntime::new();
    registry.register(Arc::new(Limited(claude, agy_limit)), Some(fake_claude));
    let sock_dir = tempfile::tempdir().unwrap();
    let mut cfg = SessionManagerConfig::production(sock_dir.path().join("office.sock"));
    cfg.runtimes = registry;
    cfg.helper_dir = Some(bin_dir.path().to_path_buf());
    let resolved_ids = Arc::new(std::sync::Mutex::new(Vec::new()));
    cfg.attachment_resolver = Some(Arc::new(RecordingAttachmentResolver {
        resolved: Arc::clone(&resolved_ids),
    }));
    let manager = Arc::new(SessionManager::new(Arc::clone(&office), cfg));
    SessionManager::attach_self(&manager);

    let make_record = |document: String| crate::recovery::ContextProjectionRecord {
        employee_id: agent.clone(),
        imported_by_name: "Owner".into(),
        imported_by_handle: None,
        imported_by_relation: "owner".into(),
        imported_at: "2026-12-03T00:00:00Z".into(),
        packet: org_agent_runtime::carryover::ContextProjectionPacket::from_manual_document(
            document,
            &org_context_projection::sha256_hex,
        ),
    };

    // Case 1: Fits on the last CarryoverPart — single turn carries carryover + objective +
    // attachment manifest, no detached empty-text turn, and serving_task reports Running.
    manager
        .store()
        .carryover()
        .write_carryover(&make_record("### summary\nsmall-carryover".into()))
        .unwrap();
    assert_eq!(
        manager.enqueue_wake(
            &agent,
            crate::wake::PendingWakeItem {
                item_id: "wake-folded".into(),
                kind: crate::wake::WakeKind::TaskAssignment,
                sender_id: owner.clone(),
                sender_name: "Owner".into(),
                sender_handle: None,
                sender_relation: None,
                sender_is_person: true,
                conversation_id: None,
                audience: None,
                source_id: "T-HOLD-1".into(),
                summary: "work-with-attachment-folded".into(),
                attachment_ids: vec!["att-folded".into()],
                enqueued_at_ms: crate::credentials::now_ms(),
                session_affinity: None,
                model_override: None,
                effort_override: None,
            },
        ),
        crate::wake::WakeOutcome::Started
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&received).is_ok_and(|t| t.contains("work-with-attachment-folded")) {
        assert!(Instant::now() < deadline, "folded turn never arrived");
        std::thread::sleep(Duration::from_millis(10));
    }
    let task_run = manager
        .task_run(&owner, &agent, "T-HOLD-1")
        .expect("task_run active during folded carryover turn");
    assert_eq!(task_run.state, TaskRunState::Running);
    fs::write(&gate, "go").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while manager
        .inspect_session(&owner, Some(&agent))
        .ok()
        .is_none_or(|r| r.session.state != SessionState::Idle)
    {
        assert!(Instant::now() < deadline, "session never settled idle");
        std::thread::sleep(Duration::from_millis(10));
    }
    let sent: Vec<String> = fs::read_to_string(&received)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        sent.len(),
        1,
        "folded attachment must not enqueue a separate empty-text turn"
    );
    assert!(sent[0].contains("small-carryover"));
    assert!(sent[0].contains("work-with-attachment-folded"));
    assert!(sent[0].contains("att-folded.txt"));
    assert_eq!(*resolved_ids.lock().unwrap(), vec!["att-folded".to_owned()]);
    let _ = manager.stop_session(&agent, "case-2");
    let _ = fs::remove_file(&received);
    let _ = fs::remove_file(&gate);
    resolved_ids.lock().unwrap().clear();

    // Case 2: Last carryover part (~126 KiB) + capped wake body (~2 KiB) and framing > agy_limit (128 KiB) —
    // carryover arrives first, then the launch turn arrives next with attachment + serving_task.
    let big_doc = format!("### summary\nbig-carryover {}", "c".repeat(126 * 1024));
    let big_summary = format!(
        "work-queued-next {}",
        "q".repeat(crate::wake::MAX_WAKE_ITEM_BODY_BYTES)
    );
    manager
        .store()
        .carryover()
        .write_carryover(&make_record(big_doc))
        .unwrap();
    assert_eq!(
        manager.enqueue_wake(
            &agent,
            crate::wake::PendingWakeItem {
                item_id: "wake-queued".into(),
                kind: crate::wake::WakeKind::TaskAssignment,
                sender_id: owner.clone(),
                sender_name: "Owner".into(),
                sender_handle: None,
                sender_relation: None,
                sender_is_person: true,
                conversation_id: None,
                audience: None,
                source_id: "T-HOLD-2".into(),
                summary: big_summary,
                attachment_ids: vec!["att-queued".into()],
                enqueued_at_ms: crate::credentials::now_ms(),
                session_affinity: None,
                model_override: None,
                effort_override: None,
            },
        ),
        crate::wake::WakeOutcome::Started
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&received).is_ok_and(|t| t.contains("work-queued-next")) {
        assert!(
            Instant::now() < deadline,
            "queued follow-up turn never arrived"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let task_run = manager
        .task_run(&owner, &agent, "T-HOLD-2")
        .expect("task_run active during queued follow-up turn");
    assert_eq!(task_run.state, TaskRunState::Running);
    fs::write(&gate, "go").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while manager
        .inspect_session(&owner, Some(&agent))
        .ok()
        .is_none_or(|r| r.session.state != SessionState::Idle)
    {
        assert!(Instant::now() < deadline, "session never settled idle");
        std::thread::sleep(Duration::from_millis(10));
    }
    let sent: Vec<String> = fs::read_to_string(&received)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        sent.len(),
        2,
        "expected 1 carryover part + 1 queued launch turn"
    );
    assert!(sent[0].contains("big-carryover"));
    assert!(!sent[0].contains("work-queued-next"));
    assert!(!sent[0].contains("att-queued.txt"));
    assert!(sent[1].contains("work-queued-next"));
    assert!(sent[1].contains("att-queued.txt"));
    assert_eq!(*resolved_ids.lock().unwrap(), vec!["att-queued".to_owned()]);
    assert!(!manager.store().carryover().has_carryover(&agent));
    manager.shutdown("done");
}

#[test]
fn import_conflicts_discard_staged_parts() {
    let f = fixture(&[]);
    let send = |offset, part: &str, digest: Option<String>| {
        call::<MemberConversationImport>(
            &f,
            &f.owner,
            &MemberConversationImportParams {
                command_id: new_uuid_v7(),
                employee_id: f.agent.clone(),
                offset,
                part: part.into(),
                digest,
            },
        )
    };
    let path = f
        .manager
        .store()
        .carryover()
        .carryover_part_path(&f.agent)
        .unwrap();
    assert!(!send(0, "first", None).unwrap().committed);
    assert!(path.exists());
    assert_eq!(
        send(9, "second", None).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert!(!path.exists());
    assert!(!send(0, "first", None).unwrap().committed);
    assert_eq!(
        send(5, "second", Some("0".repeat(64))).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert!(!path.exists());
    assert!(!f.manager.store().carryover().has_carryover(&f.agent));
}

#[test]
fn fresh_failover_restarts_carryover_from_first_part_and_keeps_launch() {
    for reason in ["warm_route_stale", "resume_failed"] {
        let f = fixture(&[]);
        let store = f.manager.store().carryover();
        let record = crate::recovery::ContextProjectionRecord {
            employee_id: f.agent.clone(),
            imported_by_name: "Owner".into(),
            imported_by_handle: None,
            imported_by_relation: "owner".into(),
            imported_at: "2026-12-03T00:00:00Z".into(),
            packet: org_agent_runtime::carryover::ContextProjectionPacket::from_manual_document(
                "### summary\noriginal-summary\n\n### user\nsecond-part".into(),
                &org_context_projection::sha256_hex,
            ),
        };
        store.write_carryover(&record).unwrap();
        let (_, digest, _) = store.pending_carryover(&f.agent).unwrap().unwrap();
        store.advance_carryover(
            &f.agent,
            &digest,
            crate::recovery::CarryoverProgress {
                parts: 1,
                bytes: record.packet.render_document().find("### user").unwrap() as u64,
            },
        );
        crate::manager::run_failover_relaunch(
            &f.manager,
            crate::pump::FailoverRequest {
                employee_id: f.agent.clone(),
                failed_run_id: "gone".into(),
                failed_runtime_id: "claude".into(),
                failed_runtime_session_id: None,
                failed_connection_id: f.conn.clone(),
                failed_auth_mode: None,
                objective: "preserved-launch".into(),
                attachment_ids: Vec::new(),
                workspace: None,
                task_ref: None,
                tried_connections: Vec::new(),
                oauth_refresh_attempted: false,
                oauth_token_fp: None,
                reason,
                rate_limit_resets_at: None,
                stop_epoch: 0,
                partition: None,
                turn_override: Default::default(),
            },
        );
        let opening = f._dirs.0.path().join("opening.log");
        let deadline = Instant::now() + Duration::from_secs(10);
        while store.has_carryover(&f.agent) {
            assert!(
                Instant::now() < deadline,
                "{reason}: carryover was not completed"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let text = fs::read_to_string(opening).unwrap();
        assert!(
            text.contains("original-summary")
                && text.contains("second-part")
                && text.contains("preserved-launch"),
            "{reason}: {text}"
        );
        let _ = f.manager.stop_session(&f.agent, "next");
    }
}
