//! Real-binary integration tests for `agent-os agent clear-stall` and `recovery_required`
//! `next_action` hints (`T-A417` / `TASK-410`).

use std::io::BufReader;
use std::os::unix::net::UnixListener;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

use org_proto::{frame, ApiError, ErrorCode, Request, Response};
use serde_json::{json, Value};

const OFFICE_ID: &str = "0193a5c0-0000-7000-8000-000000000000";
const ORG_ID: &str = "0193a5c0-0000-7000-8000-000000000099";
const OWNER_ID: &str = "0193a5c0-0000-7000-8000-000000000002";
const UI_ENG_ID: &str = "0193a5c0-0000-7000-8000-000000000051";
const HEALTHY_ID: &str = "0193a5c0-0000-7000-8000-000000000052";
const EXPLICIT_KEY: &str = "0193a5c0-0000-7000-8000-000000000888";
const OWNER_TOKEN: &str = "owner-session-token-0123456789abcdef";
const AGENT_TOKEN: &str = "agent-session-token-0123456789abcdef";

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-os"));
    cmd.env_remove("AGENT_OS_SOCKET")
        .env_remove("AGENT_OS_OFFICE")
        .env_remove("AGENT_OS_RUNTIME_DIR")
        .env_remove("ORG_OFFICE_HOME")
        .env_remove("AGENT_OS_SESSION_TOKEN")
        .env_remove("AGENT_OS_BINDING_FILE")
        .env_remove("AGENT_OS_AGENT_ID")
        .env_remove("AGENT_OS_FORMAT")
        .env("AGENT_OS_STATE_DIR", "/nonexistent/agent-os-test-state");
    cmd
}

fn hello_response(id: u64) -> Response {
    Response::ok::<org_proto::Hello>(
        id,
        &org_proto::HelloResult::office(
            "0.1.0",
            "test-host",
            org_proto::OfficeHello {
                organization_name: "Acme".into(),
                office: org_proto::OfficeInfo {
                    id: OFFICE_ID.into(),
                    organization_id: ORG_ID.into(),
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
    .unwrap()
}

fn session_view(employee_id: &str, state: &str, recovery_required: bool) -> Value {
    json!({
        "employee_id": employee_id,
        "office_id": OFFICE_ID,
        "state": state,
        "private_home": "/tmp/agent/home",
        "same_user_isolation_notice": "same-user notice",
        "permission_preset": "autonomous_sandboxed",
        "sandbox_enabled": true,
        "consecutive_stalls": 0,
        "stall_locked": false,
        "recovery_required": recovery_required,
        "usage": {
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_read_tokens": 0,
            "subagent_invocations": 0
        }
    })
}

#[test]
fn clear_stall_help_and_schema_run_without_binding() {
    let help = bin()
        .args(["agent", "clear-stall", "--help"])
        .output()
        .unwrap();
    assert_eq!(help.status.code(), Some(0));
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(
        text.contains("Use when:") && text.contains("--member"),
        "{text}"
    );

    let schema = bin()
        .args(["agent", "clear-stall", "--schema"])
        .output()
        .unwrap();
    assert_eq!(schema.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&schema.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert!(env["data"]["input"]["properties"]["member"].is_object());
    assert!(env["data"]["output"]["properties"]["recovery_required"].is_object());
}

#[test]
fn clear_stall_and_recovery_next_action_over_real_office_socket() {
    let dir = tempfile::Builder::new().prefix("aos-cs").tempdir().unwrap();
    let sock = dir.path().join("office.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let recorded: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let server_recorded = Arc::clone(&recorded);

    let server = thread::spawn(move || {
        // 7 CLI invocations below.
        for _ in 0..7 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut is_owner = false;
            while let Ok(Some(req)) = frame::read_message::<Request>(&mut reader) {
                let resp = match req.method.as_str() {
                    "hello" => hello_response(req.id),
                    "msg.bind" => {
                        let token = req.params["session_token"].as_str().unwrap_or("");
                        is_owner = token == OWNER_TOKEN;
                        let member_id = if is_owner { OWNER_ID } else { UI_ENG_ID };
                        Response {
                            id: req.id,
                            outcome: org_proto::Outcome::Result(json!({
                                "member_id": member_id,
                                "office_id": OFFICE_ID
                            })),
                            waiting_messages: None,
                        }
                    }
                    "who" => {
                        server_recorded
                            .lock()
                            .unwrap()
                            .push(("who".into(), req.params.clone()));
                        let member = req.params["member"].as_str().unwrap_or("");
                        let cards = match member {
                            "@ui-eng" | "ui-eng" | UI_ENG_ID => vec![json!({
                                "id": UI_ENG_ID,
                                "name": "UI Engineer",
                                "handle": "ui-eng",
                                "kind": "agent",
                                "owner": false,
                                "agent_status": "active",
                                "role_title": "UI Engineer",
                                "presence": "unable_to_run",
                                "revision": 2,
                                "teams": []
                            })],
                            "@healthy" | "healthy" | HEALTHY_ID => vec![json!({
                                "id": HEALTHY_ID,
                                "name": "Healthy",
                                "handle": "healthy",
                                "kind": "agent",
                                "owner": false,
                                "agent_status": "active",
                                "role_title": "Engineer",
                                "presence": "available",
                                "revision": 1,
                                "teams": []
                            })],
                            _ => vec![],
                        };
                        Response {
                            id: req.id,
                            outcome: org_proto::Outcome::Result(json!({ "members": cards })),
                            waiting_messages: None,
                        }
                    }
                    "member.session_clear_stall" => {
                        server_recorded
                            .lock()
                            .unwrap()
                            .push(("member.session_clear_stall".into(), req.params.clone()));
                        if !is_owner {
                            Response::error(
                                req.id,
                                ApiError::new(
                                    ErrorCode::NotAuthorized,
                                    "only the organization owner may perform this session operation",
                                ),
                            )
                        } else {
                            let emp = req.params["employee_id"].as_str().unwrap_or("");
                            Response {
                                id: req.id,
                                outcome: org_proto::Outcome::Result(session_view(
                                    emp, "idle", false,
                                )),
                                waiting_messages: None,
                            }
                        }
                    }
                    "member.session_inspect" => {
                        server_recorded
                            .lock()
                            .unwrap()
                            .push(("member.session_inspect".into(), req.params.clone()));
                        let emp = req.params["employee_id"].as_str().unwrap_or(UI_ENG_ID);
                        let body = if emp == HEALTHY_ID {
                            json!({
                                "session": session_view(HEALTHY_ID, "running", false),
                                "accepted_commands_count": 3,
                                "spec_hash": "0123456789abcdef",
                                "presence": "busy"
                            })
                        } else {
                            json!({
                                "session": session_view(UI_ENG_ID, "recovery_required", true),
                                "accepted_commands_count": 0,
                                "spec_hash": "0123456789abcdef",
                                "presence": "unable_to_run",
                                "blocker": {
                                    "kind": "recovery_required",
                                    "reason": "wake interrupted twice"
                                }
                            })
                        };
                        Response {
                            id: req.id,
                            outcome: org_proto::Outcome::Result(body),
                            waiting_messages: None,
                        }
                    }
                    other => panic!("unexpected method `{other}`"),
                };
                frame::write_message(&mut stream, &resp).unwrap();
            }
        }
    });

    // 1. Owner clears stall via @handle -> resolves via `who`, sends UUIDv7 + command_id.
    let ok_handle = bin()
        .args(["agent", "clear-stall", "--member", "@ui-eng"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_AGENT_ID", OWNER_ID)
        .env("AGENT_OS_SESSION_TOKEN", OWNER_TOKEN)
        .output()
        .unwrap();
    assert_eq!(
        ok_handle.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&ok_handle.stdout),
        String::from_utf8_lossy(&ok_handle.stderr)
    );
    let env: Value = serde_json::from_slice(&ok_handle.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["data"]["employee_id"], UI_ENG_ID);
    assert_eq!(env["data"]["recovery_required"], false);
    assert_eq!(env["data"]["state"], "idle");

    // 2. Owner clears stall via UUID + explicit --idempotency-key (skips `who`).
    let ok_uuid = bin()
        .args([
            "agent",
            "clear-stall",
            "--member",
            UI_ENG_ID,
            "--idempotency-key",
            EXPLICIT_KEY,
        ])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_AGENT_ID", OWNER_ID)
        .env("AGENT_OS_SESSION_TOKEN", OWNER_TOKEN)
        .output()
        .unwrap();
    assert_eq!(ok_uuid.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&ok_uuid.stdout).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["meta"]["operation_id"], EXPLICIT_KEY);

    // 3. Non-owner agent is refused with `not_authorized` by server enforcement.
    let denied = bin()
        .args(["agent", "clear-stall", "--member", "@ui-eng"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_AGENT_ID", UI_ENG_ID)
        .env("AGENT_OS_SESSION_TOKEN", AGENT_TOKEN)
        .output()
        .unwrap();
    assert_eq!(denied.status.code(), Some(1));
    let env: Value = serde_json::from_slice(&denied.stdout).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "not_authorized");

    // 4. `session inspect` on recovery_required includes `next_action`.
    let inspect_recovery = bin()
        .args(["session", "inspect", "--employee-id", UI_ENG_ID])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_AGENT_ID", OWNER_ID)
        .env("AGENT_OS_SESSION_TOKEN", OWNER_TOKEN)
        .output()
        .unwrap();
    assert_eq!(inspect_recovery.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&inspect_recovery.stdout).unwrap();
    assert!(env["data"]["next_action"]
        .as_str()
        .unwrap()
        .contains(&format!(
            "agentic-org agent clear-stall --member {UI_ENG_ID}"
        )));

    // 5. `session inspect` on healthy agent omits `next_action`.
    let inspect_healthy = bin()
        .args(["session", "inspect", "--employee-id", HEALTHY_ID])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_AGENT_ID", OWNER_ID)
        .env("AGENT_OS_SESSION_TOKEN", OWNER_TOKEN)
        .output()
        .unwrap();
    assert_eq!(inspect_healthy.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&inspect_healthy.stdout).unwrap();
    assert!(env["data"].get("next_action").is_none());

    // 6. `agent inspect` on recovery_required agent includes `next_action` with @handle.
    let agent_recovery = bin()
        .args(["agent", "inspect", "--member", "@ui-eng"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_AGENT_ID", OWNER_ID)
        .env("AGENT_OS_SESSION_TOKEN", OWNER_TOKEN)
        .output()
        .unwrap();
    assert_eq!(agent_recovery.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&agent_recovery.stdout).unwrap();
    assert!(env["data"]["next_action"]
        .as_str()
        .unwrap()
        .contains("agentic-org agent clear-stall --member @ui-eng"));

    // 7. `agent inspect` on healthy agent omits `next_action`.
    let agent_healthy = bin()
        .args(["agent", "inspect", "--member", "@healthy"])
        .env("AGENT_OS_SOCKET", &sock)
        .env("AGENT_OS_AGENT_ID", OWNER_ID)
        .env("AGENT_OS_SESSION_TOKEN", OWNER_TOKEN)
        .output()
        .unwrap();
    assert_eq!(agent_healthy.status.code(), Some(0));
    let env: Value = serde_json::from_slice(&agent_healthy.stdout).unwrap();
    assert!(env["data"].get("next_action").is_none());

    server.join().unwrap();

    // Verify wire parameters on the two owner clear-stall calls.
    let calls = recorded.lock().unwrap();
    let clear_calls: Vec<&Value> = calls
        .iter()
        .filter(|(m, _)| m == "member.session_clear_stall")
        .map(|(_, p)| p)
        .collect();
    assert_eq!(clear_calls.len(), 3);
    assert_eq!(clear_calls[0]["employee_id"], UI_ENG_ID);
    assert!(org_proto::is_uuid_v7(
        clear_calls[0]["command_id"].as_str().unwrap()
    ));
    assert_eq!(
        *clear_calls[1],
        json!({ "command_id": EXPLICIT_KEY, "employee_id": UI_ENG_ID })
    );
}
