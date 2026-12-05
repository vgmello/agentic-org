//! Real-binary integration tests for `agent-os` on `org-command`.

use std::fs::{self, Permissions};
use std::io::BufReader;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::process::Command;
use std::thread;

use org_proto::directory::{DirectoryCard, MemberPresence, Who, WhoResult};
use org_proto::org::{Member, MemberKind, OrgSnapshot, OrgSnapshotCall, Position, Team};
use org_proto::{frame, Hello, HelloResult, MemberKind as ProtoMemberKind, Request, Response};
use serde_json::Value;

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-os"));
    cmd.env_remove("AGENT_OS_SOCKET")
        .env_remove("AGENT_OS_OFFICE")
        .env_remove("AGENT_OS_RUNTIME_DIR")
        .env_remove("ORG_OFFICE_HOME")
        .env_remove("AGENT_OS_SESSION_TOKEN")
        .env_remove("AGENT_OS_AGENT_ID")
        .env_remove("AGENT_OS_FORMAT")
        // No signed-in workspace of the account running the tests is ever picked up.
        .env("AGENT_OS_STATE_DIR", "/nonexistent/agent-os-test-state");
    cmd
}

#[test]
fn help_schema_and_version_run_without_binding() {
    let help = bin().arg("--help").output().unwrap();
    assert!(help.status.success());
    let stdout = String::from_utf8(help.stdout).unwrap();
    assert!(
        stdout.contains("org") && stdout.contains("team"),
        "{stdout}"
    );

    let schema = bin().args(["team", "list", "--schema"]).output().unwrap();
    assert!(schema.status.success());
    let env: Value = serde_json::from_slice(&schema.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert!(env["data"]["output"].is_object());

    let ver = bin().arg("--version").output().unwrap();
    assert!(ver.status.success());
    assert!(String::from_utf8(ver.stdout)
        .unwrap()
        .starts_with("agent-os "));
}

#[test]
fn short_help_and_command_examples_run_without_binding() {
    let long = bin().arg("--help").output().unwrap();
    let short = bin().arg("-h").output().unwrap();
    assert_eq!(short.status.code(), Some(0));
    assert_eq!(short.stdout, long.stdout);
    let command = bin().args(["team", "list", "-h"]).output().unwrap();
    assert_eq!(command.status.code(), Some(0));
    let text = String::from_utf8(command.stdout).unwrap();
    assert!(text.contains("\nExample:\n  agent-os team list"), "{text}");
}

#[test]
fn a_closed_standard_output_keeps_the_exit_code_without_a_panic() {
    // A refusal (unbound `team list`, exit 1) stays a refusal when its reader went away.
    for (args, code) in [
        (&["--help"][..], 0),
        (&["team", "list", "--schema"], 0),
        (&["--version"], 0),
        (&["team", "list"], 1),
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = bin().args(args).stdout(writer).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        assert!(
            out.stderr.is_empty(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn unbound_session_attach_refuses_like_a_one_shot_command() {
    let one_shot = bin().args(["team", "list"]).output().unwrap();
    let attach = bin()
        .args(["session", "attach"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    // The same envelope, byte for byte: `data` null, `meta` {}, the refusal's own hint, and
    // exit 1 (a refusal), not 2 (a command line that cannot be read).
    assert_eq!(attach.status.code(), Some(1));
    assert_eq!(attach.stdout, one_shot.stdout);
    let env: Value = serde_json::from_slice(&attach.stdout).unwrap();
    assert_eq!(env["data"], Value::Null);
    assert_eq!(env["meta"], serde_json::json!({}));
    assert_eq!(env["error"]["code"], "not_authorized");
    let hint = env["error"]["hint"].as_str().unwrap();
    assert!(
        !hint.is_empty() && !hint.contains("one JSON object per line"),
        "{hint}"
    );
}

#[test]
fn invalid_cli_exits_2_and_unbound_call_refuses_with_not_authorized() {
    let bad = bin()
        .args(["team", "list", "extra-positional"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let env: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "invalid_request");

    let unbound = bin().args(["team", "list"]).output().unwrap();
    assert_eq!(unbound.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&unbound.stdout).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "not_authorized");
}

#[test]
fn bound_agent_os_reads_teams_and_directory_over_office_socket() {
    let dir = tempfile::Builder::new().prefix("aos").tempdir().unwrap();
    let sock = dir.path().join("office.sock");
    let listener = UnixListener::bind(&sock).unwrap();

    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            while let Ok(Some(line)) = frame::read_line(&mut reader) {
                let req: Request = serde_json::from_slice(&line).unwrap();
                let resp = if req.is::<Hello>() {
                    let hello: HelloResult = serde_json::from_value(serde_json::json!({
                        "api_version": 2,
                        "server_version": "test",
                        "capabilities": []
                    }))
                    .unwrap();
                    Response::ok::<Hello>(req.id, &hello).unwrap()
                } else if req.is::<OrgSnapshotCall>() {
                    Response::ok::<OrgSnapshotCall>(
                        req.id,
                        &OrgSnapshot {
                            position: Position { epoch: 1, seq: 3 },
                            teams: vec![Team {
                                id: "0193a5c0-0000-7000-8000-000000000001".into(),
                                slug: "core".into(),
                                name: "Core".into(),
                                owner_team_id: None,
                                lead_member_id: None,
                                version: 1,
                            }],
                            members: vec![Member {
                                session_mode: None,
                                external_session: None,
                                id: "0193a5c0-0000-7000-8000-000000000002".into(),
                                kind: MemberKind::Person,
                                name: "Owner".into(),
                                handle: Some("owner".into()),
                                home_team_id: Some("0193a5c0-0000-7000-8000-000000000001".into()),
                                role_id: None,
                                title_in_team: None,
                                contact: None,
                                owner: true,
                                office_id: None,
                                agent: None,
                                reports_to_member_id: None,
                                created_at: None,
                                version: 1,
                            }],
                            projects: vec![],
                            project_teams: vec![],
                        },
                    )
                    .unwrap()
                } else if req.is::<Who>() {
                    Response::ok::<Who>(
                        req.id,
                        &WhoResult {
                            members: vec![DirectoryCard {
                                session_mode: None,
                                external_session: None,
                                id: "0193a5c0-0000-7000-8000-000000000002".into(),
                                name: "Owner".into(),
                                handle: Some("owner".into()),
                                kind: ProtoMemberKind::Person,
                                owner: true,
                                agent_status: None,
                                role_title: None,
                                teams: vec![],
                                reports_to: None,
                                office: None,
                                presence: MemberPresence::Offline,
                                revision: 1,
                                last_seen_at: None,
                                status: None,
                                status_expires_at: None,
                                current_task_id: None,
                                managed_home: None,
                            }],
                        },
                    )
                    .unwrap()
                } else {
                    panic!("unexpected method: {}", req.method);
                };
                frame::write_message(&mut stream, &resp).unwrap();
            }
        }
    });

    let teams = bin()
        .args(["team", "list"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert!(
        teams.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&teams.stdout),
        String::from_utf8_lossy(&teams.stderr)
    );
    let env: Value = serde_json::from_slice(&teams.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["data"][0]["name"], "Core");

    let person = bin()
        .args(["person", "inspect", "--member", "owner"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert!(person.status.success());
    let env: Value = serde_json::from_slice(&person.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["data"]["handle"], "owner");

    server.join().unwrap();
}

#[test]
fn a_selected_office_with_a_denied_runtime_directory_reports_permission_denied() {
    let dir = tempfile::Builder::new()
        .prefix("aos-denied")
        .tempdir()
        .unwrap();
    let office_sockets = dir.path().join("o");
    fs::create_dir(&office_sockets).unwrap();
    let permissions = fs::metadata(dir.path()).unwrap().permissions();
    fs::set_permissions(dir.path(), Permissions::from_mode(0o600)).unwrap();
    let access = fs::metadata(&office_sockets);
    // An elevated test account may traverse the directory despite its mode.
    let output = access.is_err().then(|| {
        bin()
            .arg("whoami")
            .env("AGENT_OS_OFFICE", "0193a5c0-0000-7000-8000-0000000000aa")
            .env("AGENT_OS_RUNTIME_DIR", dir.path())
            .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
            .output()
    });
    fs::set_permissions(dir.path(), permissions).unwrap();
    let Some(output) = output else {
        return;
    };
    assert_eq!(
        access.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let output = output.unwrap();
    assert_eq!(output.status.code(), Some(1));
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["error"]["code"], "unavailable");
    let hint = envelope["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("session sandbox"), "{envelope}");
}

#[test]
fn selected_office_uuid_addressing_and_unknown_office_or_agent_refusals() {
    let dir = tempfile::Builder::new()
        .prefix("aos-sel")
        .tempdir()
        .unwrap();
    let office_id = "0193a5c0-0000-7000-8000-0000000000aa";
    let missing_office_id = "0193a5c0-0000-7000-8000-0000000000bb";
    let sock = org_proto::location::selected_office_socket_in(dir.path(), office_id).unwrap();
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&sock).unwrap();

    // 1. Unknown office ID is refused before any RPC, naming the requested office.
    let missing = bin()
        .args(["team", "list"])
        .env("AGENT_OS_OFFICE", missing_office_id)
        .env("AGENT_OS_RUNTIME_DIR", dir.path())
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "not_found");
    assert!(
        env["error"]["message"]
            .as_str()
            .unwrap()
            .contains(missing_office_id),
        "{env}"
    );

    // 2. Malformed office ID is refused as invalid_request.
    let malformed = bin()
        .args(["team", "list"])
        .env("AGENT_OS_OFFICE", "../escape")
        .env("AGENT_OS_RUNTIME_DIR", dir.path())
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert_eq!(malformed.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&malformed.stdout).unwrap();
    assert_eq!(env["error"]["code"], "invalid_request");

    // 3. Valid selected office UUIDv7 connects via `<runtime>/o/<last-12-hex>/s.sock`, verifies
    //    `hello.office.office.id == office_id`, and refuses unknown agent bind with details.
    let server = thread::spawn(move || {
        for call_idx in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            while let Ok(Some(line)) = frame::read_line(&mut reader) {
                let req: Request = serde_json::from_slice(&line).unwrap();
                let resp = if req.is::<Hello>() {
                    let hello: HelloResult = serde_json::from_value(serde_json::json!({
                        "api_version": 1,
                        "server_version": "test",
                        "host": "test",
                        "capabilities": [],
                        "office": {
                            "office": {
                                "id": office_id,
                                "organization_id": "0193a5c0-0000-7000-8000-000000000001",
                                "name": "HQ",
                                "role": "hq",
                                "host": "test",
                                "status": "active"
                            },
                            "organization_name": "Example"
                        }
                    }))
                    .unwrap();
                    Response::ok::<Hello>(req.id, &hello).unwrap()
                } else if call_idx == 0 && req.is::<OrgSnapshotCall>() {
                    Response::ok::<OrgSnapshotCall>(
                        req.id,
                        &OrgSnapshot {
                            position: Position { epoch: 1, seq: 1 },
                            teams: vec![Team {
                                id: "0193a5c0-0000-7000-8000-000000000001".into(),
                                slug: "selected".into(),
                                name: "Selected".into(),
                                owner_team_id: None,
                                lead_member_id: None,
                                version: 1,
                            }],
                            members: vec![],
                            projects: vec![],
                            project_teams: vec![],
                        },
                    )
                    .unwrap()
                } else {
                    Response::error(
                        req.id,
                        org_proto::ApiError::new(
                            org_proto::ErrorCode::NotAuthorized,
                            "unknown agent",
                        ),
                    )
                };
                frame::write_message(&mut stream, &resp).unwrap();
            }
        }
    });

    let ok = bin()
        .args(["team", "list"])
        .env("AGENT_OS_OFFICE", office_id)
        .env("AGENT_OS_RUNTIME_DIR", dir.path())
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&ok.stdout),
        String::from_utf8_lossy(&ok.stderr)
    );
    let env: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["data"][0]["name"], "Selected");

    let bad_agent = bin()
        .args(["team", "list"])
        .env("AGENT_OS_OFFICE", office_id)
        .env("AGENT_OS_RUNTIME_DIR", dir.path())
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .env("AGENT_OS_AGENT_ID", "0193a5c0-0000-7000-8000-0000000000ff")
        .output()
        .unwrap();
    assert_eq!(bad_agent.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&bad_agent.stdout).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "not_authorized");
    let msg = env["error"]["message"].as_str().unwrap();
    assert!(
        msg.contains(office_id) && msg.contains("0193a5c0-0000-7000-8000-0000000000ff"),
        "{msg}"
    );

    server.join().unwrap();
}

#[test]
fn c2_cli14_roles_and_hr_hire_authorized_and_unauthorized() {
    use org_proto::hiring::{
        HireOpResult, HrHire, RoleInspect, RoleList, RoleListResult, RoleRecord,
    };
    use org_proto::msg::{MsgBind, MsgBindResult};

    let dir = tempfile::Builder::new().prefix("aos-c2").tempdir().unwrap();
    let sock = dir.path().join("office.sock");
    let listener = UnixListener::bind(&sock).unwrap();

    let authorized_agent = "0193a5c0-0000-7000-8000-0000000000a1";
    let unauthorized_agent = "0193a5c0-0000-7000-8000-0000000000a2";

    let server = thread::spawn(move || {
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut bound: Option<String> = None;
            while let Ok(Some(line)) = frame::read_line(&mut reader) {
                let req: Request = serde_json::from_slice(&line).unwrap();
                let resp = if req.is::<Hello>() {
                    let hello: HelloResult = serde_json::from_value(serde_json::json!({
                        "api_version": 2,
                        "server_version": "test",
                        "capabilities": []
                    }))
                    .unwrap();
                    Response::ok::<Hello>(req.id, &hello).unwrap()
                } else if req.is::<MsgBind>() {
                    let p: org_proto::msg::MsgBindParams =
                        serde_json::from_value(req.params.clone()).unwrap();
                    bound = p.member.clone();
                    Response::ok::<MsgBind>(
                        req.id,
                        &MsgBindResult {
                            member_id: bound.clone(),
                            office_id: "0193a5c0-0000-7000-8000-0000000000f1".into(),
                        },
                    )
                    .unwrap()
                } else if req.is::<RoleList>() {
                    Response::ok::<RoleList>(
                        req.id,
                        &RoleListResult {
                            roles: vec![RoleRecord {
                                id: "0193a5c0-0000-7000-8000-000000000040".into(),
                                key: Some("backend-engineer".into()),
                                name: "Backend Engineer".into(),
                                body: "Builds Rust services.".into(),
                                revision: 1,
                                created_at: None,
                                created_by_kind: None,
                                created_by_id: None,
                                updated_at: None,
                                updated_by_kind: None,
                                updated_by_id: None,
                            }],
                        },
                    )
                    .unwrap()
                } else if req.is::<RoleInspect>() {
                    Response::ok::<RoleInspect>(
                        req.id,
                        &RoleRecord {
                            id: "0193a5c0-0000-7000-8000-000000000040".into(),
                            key: Some("backend-engineer".into()),
                            name: "Backend Engineer".into(),
                            body: "Builds Rust services.".into(),
                            revision: 1,
                            created_at: None,
                            created_by_kind: None,
                            created_by_id: None,
                            updated_at: None,
                            updated_by_kind: None,
                            updated_by_id: None,
                        },
                    )
                    .unwrap()
                } else if req.is::<HrHire>() {
                    if bound.as_deref() == Some(authorized_agent) {
                        assert_eq!(req.params["home_team_id"], "core");
                        assert_eq!(req.params["proposal"]["reports_to_employee_id"], "@owner");
                        assert_eq!(req.params["proposal"]["office_id"], "hq");
                        Response::ok::<HrHire>(
                            req.id,
                            &HireOpResult {
                                request_id: "0193a5c0-0000-7000-8000-000000000050".into(),
                                state: "hired".into(),
                                employee_id: Some("0193a5c0-0000-7000-8000-000000000051".into()),
                                failed_step: None,
                                revision: 1,
                                generation: 5,
                            },
                        )
                        .unwrap()
                    } else {
                        Response::error(
                            req.id,
                            org_proto::ApiError::new(
                                org_proto::ErrorCode::NotAuthorized,
                                "You don't have access to hire. Ask your team lead.",
                            ),
                        )
                    }
                } else {
                    panic!("unexpected method: {}", req.method);
                };
                frame::write_message(&mut stream, &resp).unwrap();
            }
        }
    });

    // 1. role list & role inspect
    let list = bin()
        .args(["role", "list"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .env("AGENT_OS_AGENT_ID", authorized_agent)
        .output()
        .unwrap();
    assert!(
        list.status.success(),
        "{}",
        String::from_utf8_lossy(&list.stdout)
    );
    let env: Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(env["data"][0]["key"], "backend-engineer");

    let inspect = bin()
        .args(["role", "inspect", "--role", "backend-engineer"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .env("AGENT_OS_AGENT_ID", authorized_agent)
        .output()
        .unwrap();
    assert!(inspect.status.success());
    let env: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(env["data"]["name"], "Backend Engineer");

    // 2. Authorized agent hr hire succeeds.
    let ok_hire = bin()
        .args([
            "hr",
            "hire",
            "--team",
            "core",
            "--reports-to",
            "@owner",
            "--office",
            "hq",
            "--name",
            "Turing",
            "--handle",
            "turing",
            "--reason",
            "Need backend capacity",
        ])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .env("AGENT_OS_AGENT_ID", authorized_agent)
        .output()
        .unwrap();
    assert!(
        ok_hire.status.success(),
        "{}",
        String::from_utf8_lossy(&ok_hire.stdout)
    );
    let env: Value = serde_json::from_slice(&ok_hire.stdout).unwrap();
    assert_eq!(env["data"]["state"], "hired");

    // 3. Unauthorized agent hr hire refuses with ADR-0029 message and hint.
    let denied_hire = bin()
        .args([
            "hr",
            "hire",
            "--team",
            "0193a5c0-0000-7000-8000-000000000001",
            "--name",
            "Turing",
            "--handle",
            "turing",
            "--reason",
            "Unauthorized attempt",
        ])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .env("AGENT_OS_AGENT_ID", unauthorized_agent)
        .output()
        .unwrap();
    assert_eq!(denied_hire.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&denied_hire.stdout).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "not_authorized");
    assert_eq!(
        env["error"]["message"],
        "You don't have access to hire. Ask your team lead."
    );
    assert_eq!(env["error"]["hint"], "Ask your team lead.");

    server.join().unwrap();
}

#[test]
fn session_inspect_grant_list_who_and_run_binding_refusals() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("c3-office.sock");
    let listener = UnixListener::bind(&sock).unwrap();

    let live_agent = "0193a5c0-0000-7000-8000-000000000051";
    let offboarded_agent = "0193a5c0-0000-7000-8000-000000000052";
    let expected_token = "live-run-session-token-0123456789abcdef";

    let server = thread::spawn(move || {
        for _ in 0..5 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut bound_token_ok = false;
            while let Ok(Some(req)) = frame::read_message::<Request>(&mut reader) {
                let resp = match req.method.as_str() {
                    "hello" => Response::ok::<org_proto::Hello>(
                        req.id,
                        &org_proto::HelloResult::office(
                            "0.1.0",
                            "test-host",
                            org_proto::OfficeHello {
                                organization_name: "Acme".into(),
                                office: org_proto::OfficeInfo {
                                    id: "0193a5c0-0000-7000-8000-000000000000".into(),
                                    organization_id: "0193a5c0-0000-7000-8000-000000000099".into(),
                                    name: "HQ".into(),
                                    role: org_proto::OfficeRole::Hq,
                                    host: "test-host".into(),
                                    endpoint: None,
                                    status: org_proto::OfficeStatus::Active,
                                    status_reason: None,
                                    next_restart_at: None,
                                },
                            },
                        ),
                    )
                    .unwrap(),
                    "msg.bind" => {
                        let member = req.params["member"].as_str().unwrap_or("");
                        let token = req.params["session_token"].as_str().unwrap_or("");
                        if member == live_agent && token == expected_token {
                            bound_token_ok = true;
                            Response {
                                id: req.id,
                                outcome: org_proto::Outcome::Result(serde_json::json!({
                                    "member_id": live_agent,
                                    "office_id": "0193a5c0-0000-7000-8000-000000000000"
                                })),
                                waiting_messages: None,
                            }
                        } else {
                            Response::error(
                                req.id,
                                org_proto::ApiError::new(
                                    org_proto::ErrorCode::NotAuthorized,
                                    "this office cannot bind this member",
                                ),
                            )
                        }
                    }
                    "member.session_inspect" if bound_token_ok => Response {
                        id: req.id,
                        outcome: org_proto::Outcome::Result(serde_json::json!({
                            "session": {
                                "employee_id": live_agent,
                                "office_id": "0193a5c0-0000-7000-8000-000000000000",
                                "state": "running",
                                "run_id": "run-1",
                                "session_id": "sess-1",
                                "runtime_id": "claude",
                                "private_home": "/tmp/agent/home",
                                "same_user_isolation_notice": "same-user notice",
                                "permission_preset": "workspace_edits",
                                "sandbox_enabled": true,
                                "consecutive_stalls": 0,
                                "stall_locked": false,
                                "recovery_required": false,
                                "usage": {
                                    "input_tokens": 120,
                                    "output_tokens": 45,
                                    "cache_read_tokens": 0,
                                    "subagent_invocations": 1
                                }
                            },
                            "accepted_commands_count": 2,
                            "spec_hash": "0123456789abcdef",
                            "presence": "busy", "revision": 1
                        })),
                        waiting_messages: None,
                    },
                    "member.session_grants" if bound_token_ok => Response {
                        id: req.id,
                        outcome: org_proto::Outcome::Result(serde_json::json!({
                            "employee_id": live_agent,
                            "permission_preset": "workspace_edits",
                            "permission_mode": "accept_edits",
                            "sandbox_enabled": true,
                            "writable_roots": ["/tmp/agent/home"],
                            "read_only_dirs": [],
                            "denied_write_patterns": ["/tmp/agent/home/.git/hooks/**"],
                            "denied_read_patterns": [],
                            "rules": [{"effect": "allow", "tool": "Read", "scope": "any"}]
                        })),
                        waiting_messages: None,
                    },
                    "who" if bound_token_ok => Response {
                        id: req.id,
                        outcome: org_proto::Outcome::Result(serde_json::json!({
                            "members": [{
                                "id": live_agent,
                                "name": "Ada",
                                "handle": "ada",
                                "kind": "agent",
                                "owner": false,
                                "agent_status": "active",
                                "role_title": "Engineer",
                                "presence": "busy", "revision": 1,
                                "teams": []
                            }]
                        })),
                        waiting_messages: None,
                    },
                    other => Response::error(
                        req.id,
                        org_proto::ApiError::new(
                            org_proto::ErrorCode::UnknownMethod,
                            format!("unexpected {other}"),
                        ),
                    ),
                };
                frame::write_message(&mut stream, &resp).unwrap();
            }
        }
    });

    // 0. Unbound agent-os refuses locally without connecting (CLI-12).
    let unbound = bin()
        .args(["session", "inspect"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_AGENT_ID", live_agent)
        .env_remove("AGENT_OS_SESSION_TOKEN")
        .output()
        .unwrap();
    assert_eq!(unbound.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&unbound.stdout).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "not_authorized");

    // 1. CLI-9: session inspect
    let inspect = bin()
        .args(["session", "inspect"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", expected_token)
        .env("AGENT_OS_AGENT_ID", live_agent)
        .output()
        .unwrap();
    assert!(
        inspect.status.success(),
        "{}",
        String::from_utf8_lossy(&inspect.stdout)
    );
    let env: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["data"]["session"]["state"], "running");
    assert_eq!(env["data"]["accepted_commands_count"], 2);

    // 2. CLI-10: grant list
    let grants = bin()
        .args(["grant", "list"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", expected_token)
        .env("AGENT_OS_AGENT_ID", live_agent)
        .output()
        .unwrap();
    assert!(
        grants.status.success(),
        "{}",
        String::from_utf8_lossy(&grants.stdout)
    );
    let env: Value = serde_json::from_slice(&grants.stdout).unwrap();
    assert_eq!(env["data"]["permission_preset"], "workspace_edits");
    assert_eq!(env["data"]["sandbox_enabled"], true);

    // 3. B2 Q9: agent-os who
    let who = bin()
        .args(["who"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", expected_token)
        .env("AGENT_OS_AGENT_ID", live_agent)
        .output()
        .unwrap();
    assert!(
        who.status.success(),
        "{}",
        String::from_utf8_lossy(&who.stdout)
    );
    let env: Value = serde_json::from_slice(&who.stdout).unwrap();
    assert_eq!(env["data"][0]["handle"], "ada");

    // 4. CLI-12: wrong session token refused on office bind
    let wrong_tok = bin()
        .args(["who"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "wrong-token")
        .env("AGENT_OS_AGENT_ID", live_agent)
        .output()
        .unwrap();
    assert_eq!(wrong_tok.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&wrong_tok.stdout).unwrap();
    assert_eq!(env["error"]["code"], "not_authorized");

    // 5. B2 Q9: offboarded agent bind refused
    let offboarded = bin()
        .args(["who"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", expected_token)
        .env("AGENT_OS_AGENT_ID", offboarded_agent)
        .output()
        .unwrap();
    assert_eq!(offboarded.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&offboarded.stdout).unwrap();
    assert_eq!(env["error"]["code"], "not_authorized");

    server.join().unwrap();
}

#[test]
fn task_223_offline_builtin_skills_unbound_and_fail_closed_without_flag() {
    // 1. Unbound `skill list --offline` succeeds without any office binding or socket.
    let list = bin().args(["skill", "list", "--offline"]).output().unwrap();
    assert_eq!(
        list.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&list.stdout),
        String::from_utf8_lossy(&list.stderr)
    );
    let env: Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["data"]["mode"], "offline_builtin_only");
    assert_eq!(env["data"]["org_skills_included"], false);
    assert!(env["data"]["caveat"]
        .as_str()
        .is_some_and(|c| !c.is_empty() && c.to_ascii_lowercase().contains("organization")));
    assert_eq!(env["meta"]["total"], org_agent_cli::SKILL_INDEX.len());
    let skills = env["data"]["skills"].as_array().unwrap();
    assert_eq!(skills.len(), org_agent_cli::SKILL_INDEX.len().min(20));
    assert_eq!(skills[0]["key"], "agent-os-basics");
    assert_eq!(skills[0]["source"], "built_in");

    // 2. Category filtering, pagination, and YAML format work offline.
    let filtered = bin()
        .args([
            "skill",
            "list",
            "--offline",
            "--category",
            "product_guide",
            "--limit",
            "2",
        ])
        .output()
        .unwrap();
    assert_eq!(filtered.status.code(), Some(0));
    let fenv: Value = serde_json::from_slice(&filtered.stdout).unwrap();
    assert_eq!(fenv["data"]["mode"], "offline_builtin_only");
    assert_eq!(fenv["data"]["org_skills_included"], false);
    assert_eq!(fenv["data"]["skills"].as_array().unwrap().len(), 2);
    assert_eq!(fenv["meta"]["next_cursor"], "2");
    assert!(fenv["meta"]["total"].as_u64().unwrap() >= 2);

    let yaml = bin()
        .args([
            "skill",
            "list",
            "--offline",
            "--category",
            "chief_of_staff",
            "--format",
            "yaml",
        ])
        .output()
        .unwrap();
    assert_eq!(yaml.status.code(), Some(0));
    let yaml_text = String::from_utf8(yaml.stdout).unwrap();
    assert!(
        yaml_text.contains("mode: offline_builtin_only"),
        "{yaml_text}"
    );
    assert!(
        yaml_text.contains("org_skills_included: false"),
        "{yaml_text}"
    );
    assert!(yaml_text.contains("key: tess-workflows"), "{yaml_text}");

    let bad_cat = bin()
        .args(["skill", "list", "--offline", "--category", "invalid-cat"])
        .output()
        .unwrap();
    assert_eq!(bad_cat.status.code(), Some(2));
    let benv: Value = serde_json::from_slice(&bad_cat.stdout).unwrap();
    assert_eq!(benv["ok"], false);
    assert_eq!(benv["error"]["code"], "invalid_request");

    // 3. Unbound `skill read --offline --name <valid>` returns body + explicit partial-scope metadata.
    let read = bin()
        .args(["skill", "read", "--offline", "--name", "agent-os-basics"])
        .output()
        .unwrap();
    assert_eq!(
        read.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&read.stdout)
    );
    let renv: Value = serde_json::from_slice(&read.stdout).unwrap();
    assert_eq!(renv["ok"], true);
    assert_eq!(renv["data"]["key"], "agent-os-basics");
    assert_eq!(renv["data"]["source"], "built_in");
    assert_eq!(renv["data"]["mode"], "offline_builtin_only");
    assert_eq!(renv["data"]["org_skills_included"], false);
    assert!(renv["data"]["caveat"]
        .as_str()
        .is_some_and(|c| !c.is_empty()));
    assert!(renv["data"]["body_markdown"]
        .as_str()
        .is_some_and(|body| !body.trim().is_empty()));

    // 4. Unknown skill name in offline mode returns clean NotFound with helpful hint.
    let missing = bin()
        .args(["skill", "read", "--offline", "--name", "does-not-exist"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    let menv: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(menv["ok"], false);
    assert_eq!(menv["error"]["code"], "not_found");
    assert!(menv["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("skill list --offline"));

    // 5. Unbound `skill list` and `skill read` without `--offline` fail closed with helpful hints.
    for args in [
        &["skill", "list"][..],
        &["skill", "read", "--name", "agent-os-basics"],
    ] {
        let out = bin().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let env: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(env["ok"], false);
        assert_eq!(env["error"]["code"], "not_authorized");
        let hint = env["error"]["hint"].as_str().unwrap();
        assert!(
            hint.contains("--offline") && hint.contains("agent-os login"),
            "{args:?}: {hint}"
        );
    }
}

fn spawn_mock_skill_office(sock: &std::path::Path, connections: usize) -> thread::JoinHandle<()> {
    use org_proto::processes::{
        SkillCategoryWire, SkillList, SkillListResult, SkillRead, SkillReadResult, SkillSummaryWire,
    };

    let listener = UnixListener::bind(sock).unwrap();
    thread::spawn(move || {
        for _ in 0..connections {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            while let Ok(Some(line)) = frame::read_line(&mut reader) {
                let req: Request = serde_json::from_slice(&line).unwrap();
                let resp = if req.is::<Hello>() {
                    let hello: HelloResult = serde_json::from_value(serde_json::json!({
                        "api_version": 2,
                        "server_version": "test",
                        "capabilities": []
                    }))
                    .unwrap();
                    Response::ok::<Hello>(req.id, &hello).unwrap()
                } else if req.is::<SkillList>() {
                    Response::ok::<SkillList>(
                        req.id,
                        &SkillListResult {
                            skills: vec![
                                SkillSummaryWire {
                                    key: "agent-os-basics".into(),
                                    title: "Using agent-os".into(),
                                    description: "Basics".into(),
                                    source: "built_in".into(),
                                    category: Some(SkillCategoryWire::Workflow),
                                },
                                SkillSummaryWire {
                                    key: "org-deploy-runbook".into(),
                                    title: "Org Deploy Runbook".into(),
                                    description: "Live org-pushed deploy guide.".into(),
                                    source: "organization".into(),
                                    category: Some(SkillCategoryWire::Workflow),
                                },
                            ],
                        },
                    )
                    .unwrap()
                } else if req.is::<SkillRead>() {
                    Response::ok::<SkillRead>(
                        req.id,
                        &SkillReadResult {
                            key: "org-deploy-runbook".into(),
                            title: "Org Deploy Runbook".into(),
                            description: "Live org-pushed deploy guide.".into(),
                            source: "organization".into(),
                            category: Some(SkillCategoryWire::Workflow),
                            body_markdown: "# Org Deploy\nRun smoke checks.".into(),
                        },
                    )
                    .unwrap()
                } else {
                    panic!("unexpected method: {}", req.method);
                };
                frame::write_message(&mut stream, &resp).unwrap();
            }
        }
    })
}

#[test]
fn task_223_bound_online_skill_parity_unchanged() {
    let dir = tempfile::Builder::new()
        .prefix("aos-skl")
        .tempdir()
        .unwrap();
    let sock = dir.path().join("office.sock");
    let server = spawn_mock_skill_office(&sock, 2);

    let online_list = bin()
        .args(["skill", "list"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert_eq!(online_list.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&online_list.stdout).unwrap();
    assert_eq!(env["ok"], true);
    let items = env["data"].as_array().expect("online list stays an array");
    assert_eq!(items.len(), 2);
    assert_eq!(items[1]["key"], "org-deploy-runbook");
    assert_eq!(items[1]["source"], "organization");

    let online_read = bin()
        .args(["skill", "read", "--name", "org-deploy-runbook"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert_eq!(online_read.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&online_read.stdout).unwrap();
    assert_eq!(env["data"]["key"], "org-deploy-runbook");
    assert_eq!(env["data"]["source"], "organization");
    assert!(env["data"].get("mode").is_none());
    assert!(env["data"].get("org_skills_included").is_none());
    assert!(env["data"].get("caveat").is_none());

    server.join().unwrap();
}

#[test]
fn task_223_bound_explicit_offline_bypasses_socket_and_preserves_scope() {
    let dir = tempfile::Builder::new()
        .prefix("aos-skl")
        .tempdir()
        .unwrap();
    // Unbound/missing socket path with session token set: explicit `--offline` must never dial it.
    let dead_sock = dir.path().join("closed-office.sock");

    let bound_offline_list = bin()
        .args(["skill", "list", "--offline"])
        .env("AGENT_OS_SOCKET", &dead_sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert_eq!(bound_offline_list.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&bound_offline_list.stdout).unwrap();
    assert_eq!(env["data"]["mode"], "offline_builtin_only");
    assert_eq!(env["data"]["org_skills_included"], false);
    assert!(env["data"]["caveat"]
        .as_str()
        .is_some_and(|c| !c.is_empty()));

    let bound_offline_read = bin()
        .args([
            "skill",
            "read",
            "--offline",
            "--name",
            "agent-os-basics",
            "--fields",
            "key,body_markdown",
        ])
        .env("AGENT_OS_SOCKET", &dead_sock)
        .env("AGENT_OS_SESSION_TOKEN", "session-token-fixture")
        .output()
        .unwrap();
    assert_eq!(bound_offline_read.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&bound_offline_read.stdout).unwrap();
    assert_eq!(env["data"]["key"], "agent-os-basics");
    assert_eq!(env["data"]["mode"], "offline_builtin_only");
    assert_eq!(env["data"]["org_skills_included"], false);
    assert!(env["data"]["caveat"]
        .as_str()
        .is_some_and(|c| !c.is_empty()));
}

#[test]
fn task_212_agent_os_format_precedence_and_json_before_after_subcommand() {
    // 1. AGENT_OS_FORMAT=yaml shapes offline context and offline skill list.
    let yaml_ctx = bin()
        .args(["context", "--offline"])
        .env("AGENT_OS_FORMAT", " yaml ")
        .output()
        .unwrap();
    assert_eq!(yaml_ctx.status.code(), Some(0));
    let yaml_text = String::from_utf8(yaml_ctx.stdout).unwrap();
    assert!(yaml_text.starts_with("ok: true\n"), "{yaml_text}");

    let compact_ctx = bin()
        .args(["context", "--offline"])
        .env("AGENT_OS_FORMAT", "COMPACT")
        .output()
        .unwrap();
    assert_eq!(compact_ctx.status.code(), Some(0));
    let compact_text = String::from_utf8(compact_ctx.stdout).unwrap();
    assert!(!compact_text.starts_with('{'), "{compact_text}");

    // 2. Explicit --json before OR after subcommand overrides AGENT_OS_FORMAT=yaml.
    for args in [
        &["--json", "context", "--offline"][..],
        &["context", "--offline", "--json"],
        &["--json", "skill", "list", "--offline"],
        &["skill", "list", "--offline", "--json"],
    ] {
        let out = bin()
            .args(args)
            .env("AGENT_OS_FORMAT", "yaml")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let env: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(env["ok"], true, "{args:?}");
    }

    // 3. Explicit --format overrides AGENT_OS_FORMAT (even an invalid one).
    let override_bad = bin()
        .args(["context", "--offline", "--format", "yaml"])
        .env("AGENT_OS_FORMAT", "invalid-format")
        .output()
        .unwrap();
    assert_eq!(override_bad.status.code(), Some(0));
    assert!(String::from_utf8(override_bad.stdout)
        .unwrap()
        .starts_with("ok: true\n"));

    // 4. Invalid AGENT_OS_FORMAT without explicit CLI flag exits 2 cleanly.
    let bad_env = bin()
        .args(["context", "--offline"])
        .env("AGENT_OS_FORMAT", "table")
        .output()
        .unwrap();
    assert_eq!(bad_env.status.code(), Some(2));
    let env: Value = serde_json::from_slice(&bad_env.stdout).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "invalid_request");
    assert!(env["error"]["message"]
        .as_str()
        .is_some_and(|m| m.contains("AGENT_OS_FORMAT")));

    // 5. `--input-json` carries structured JSON input cleanly alongside `--json` output.
    let input_json = bin()
        .args([
            "--json",
            "skill",
            "list",
            "--input-json",
            r#"{"offline":true,"category":"chief_of_staff"}"#,
        ])
        .env("AGENT_OS_FORMAT", "yaml")
        .output()
        .unwrap();
    assert_eq!(input_json.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&input_json.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["data"]["mode"], "offline_builtin_only");

    // 6. P1-5: lifecycle verbs (`login`, `whoami`, `logout`, `exec`) and `session attach` accept
    //    bare `--json` before OR after the verb (exit 0 for help, exit 1 when unbound/offline —
    //    never exit 2 unknown-flag usage error).
    for help_args in [
        &["--json", "whoami", "--help"][..],
        &["whoami", "--json", "--help"],
        &["--json", "logout", "--help"],
        &["logout", "--json", "--help"],
        &["--json", "login", "--help"],
        &["login", "--json", "--help"],
        &["--json", "exec", "--help"],
        &["exec", "--json", "--help"],
        &["--json", "session", "attach", "--help"],
        &["session", "attach", "--json", "--help"],
    ] {
        let out = bin().args(help_args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{help_args:?}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    let tmp_cwd = tempfile::tempdir().unwrap();
    let dead_sock = tmp_cwd.path().join("no-office.sock");
    for unbound_args in [
        &["--json", "whoami"][..],
        &["whoami", "--json"],
        &["--json", "logout"],
        &["logout", "--json"],
        &[
            "--json",
            "login",
            "--as",
            "@ada",
            "--socket",
            dead_sock.to_str().unwrap(),
        ],
        &[
            "login",
            "--as",
            "@ada",
            "--socket",
            dead_sock.to_str().unwrap(),
            "--json",
        ],
        &[
            "--json",
            "exec",
            "--as",
            "@ada",
            "--socket",
            dead_sock.to_str().unwrap(),
            "--",
            "echo",
            "--json",
        ],
        &[
            "exec",
            "--as",
            "@ada",
            "--socket",
            dead_sock.to_str().unwrap(),
            "--json",
            "--",
            "echo",
            "--json",
        ],
        &["--json", "session", "attach"],
        &["session", "attach", "--json"],
    ] {
        let out = bin()
            .args(unbound_args)
            .current_dir(tmp_cwd.path())
            .env("XDG_STATE_HOME", tmp_cwd.path().join("state"))
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(1),
            "{unbound_args:?} must fail with refusal (1), not usage (2): {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let env: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(env["ok"], false, "{unbound_args:?}");
        assert_ne!(
            env["error"]["code"], "invalid_request",
            "{unbound_args:?}: {env}"
        );
    }
}
