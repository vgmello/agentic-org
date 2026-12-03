//! Conversation carry-over (`TASK-391`): export, import and the next session opening with it.

use org_proto::conversation::{
    ConversationExportResult, MemberConversationExport, MemberConversationExportParams,
    MemberConversationImport, MemberConversationImportParams,
};
use org_proto::{ApiError, Outcome};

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
    // The pump deletes the carry-over once the opening turn is fully written to the runtime.
    let deadline = Instant::now() + Duration::from_secs(10);
    while f.manager.store().has_carryover(&f.agent) && Instant::now() < deadline {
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
    assert!(!f.manager.store().has_carryover(&f.agent));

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
    let record = |document: &str| crate::recovery::CarryoverRecord {
        version: 1,
        employee_id: "emp-1".into(),
        imported_by_name: "Owner".into(),
        imported_by_handle: None,
        imported_by_relation: "owner".into(),
        imported_at: "2026-12-03T00:00:00Z".into(),
        document: document.into(),
    };
    store.write_carryover(&record("first")).unwrap();
    let (_, delivered, _) = store.pending_carryover("emp-1").unwrap().unwrap();

    // An import committed after the start read the record is not cleared by that delivery.
    store.write_carryover(&record("second")).unwrap();
    store.clear_delivered_carryover("emp-1", &delivered);
    let (kept, second, _) = store.pending_carryover("emp-1").unwrap().unwrap();
    assert_eq!(kept.document, "second");

    // A delete that fails is never delivered again, and is deleted on the next look.
    let emp_dir = store.employee_dir("emp-1").unwrap();
    fs::set_permissions(&emp_dir, fs::Permissions::from_mode(0o500)).unwrap();
    store.clear_delivered_carryover("emp-1", &second);
    assert!(!store.has_carryover("emp-1"));
    assert!(store.pending_carryover("emp-1").unwrap().is_none());
    fs::set_permissions(&emp_dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(store.pending_carryover("emp-1").unwrap().is_none());
    assert!(!store.carryover_path("emp-1").unwrap().exists());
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
    }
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
    let record = |doc: String| crate::recovery::CarryoverRecord {
        version: 1,
        employee_id: f.agent.clone(),
        imported_by_name: "Owner".into(),
        imported_by_handle: None,
        imported_by_relation: "owner".into(),
        imported_at: "2026-12-03T00:00:00Z".into(),
        document: doc,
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
        while !fs::read_to_string(&received).is_ok_and(|t| t.contains(text)) {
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
    f.manager.store().write_carryover(&record(first)).unwrap();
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
    assert!(!f.manager.store().has_carryover(&f.agent));

    // A restart after two parts: the progress on disk, read by a fresh store, resumes the next.
    let second = document("b");
    let resume_at = second.find("### user\nb-turn-04").unwrap();
    f.manager
        .store()
        .write_carryover(&record(second.clone()))
        .unwrap();
    let digest = crate::sha256_hex(second.as_bytes());
    crate::recovery::SessionStore::new(f.office.durable_root(), &f.office.info().office_id)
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
