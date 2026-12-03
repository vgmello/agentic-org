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
    let fake_claude = write_fake_cli(bin_dir.path(), "claude", FAKE_CLAUDE);
    let mut registry = RuntimeRegistry::production();
    registry.register(
        Arc::new(org_agent_runtime_claude::ClaudeRuntime::new()),
        Some(fake_claude),
    );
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
    let objective = f
        .manager
        .store()
        .read_active_turn(&f.agent)
        .unwrap()
        .unwrap()
        .objective;
    // The pump deletes the carry-over once the opening turn is fully written to the runtime.
    let deadline = Instant::now() + Duration::from_secs(10);
    while f.manager.store().has_carryover(&f.agent) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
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
    let (_, delivered) = store.pending_carryover("emp-1").unwrap().unwrap();

    // An import committed after the start read the record is not cleared by that delivery.
    store.write_carryover(&record("second")).unwrap();
    store.clear_delivered_carryover("emp-1", &delivered);
    let (kept, second) = store.pending_carryover("emp-1").unwrap().unwrap();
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
