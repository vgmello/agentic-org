//! Operator CLI (`agentic-org`) tests for `agent clear-stall` and `recovery_required`
//! `next_action` hints (`T-A417` / `TASK-410`).

use org_agent_cli::{OfficeTransport, TransportOffice};
use org_cli_shell::context::testing::{captured, tty};
use org_cli_shell::context::Modes;
use org_cli_shell::error::CliDiagnostic;
use org_cli_shell::terminal::Terminal;
use org_command::Refusal;
use org_proto::ErrorCode;
use serde_json::{json, Value};

use super::{execute, prepare};

const AGENT_ID: &str = "0193a5c0-0000-7000-8000-000000000051";
const OFFICE_ID: &str = "0193a5c0-0000-7000-8000-000000000001";
const EXPLICIT_KEY: &str = "0193a5c0-0000-7000-8000-000000000999";

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_owned()).collect()
}

fn session_view(state: &str, recovery_required: bool) -> Value {
    json!({
        "employee_id": AGENT_ID,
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

struct OperatorStub {
    calls: Vec<(String, Value)>,
    authorized: bool,
    recovery_required: bool,
}

impl OperatorStub {
    fn new(authorized: bool, recovery_required: bool) -> Self {
        Self {
            calls: Vec::new(),
            authorized,
            recovery_required,
        }
    }
}

impl OfficeTransport for OperatorStub {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
        self.calls.push((method.to_owned(), params));
        match method {
            "who" => Ok(json!({
                "members": [{
                    "id": AGENT_ID,
                    "name": "UI Engineer",
                    "handle": "ui-eng",
                    "kind": "agent",
                    "owner": false,
                    "agent_status": "active",
                    "role_title": "UI Engineer",
                    "presence": if self.recovery_required { "unable_to_run" } else { "available" },
                    "revision": 2,
                    "teams": []
                }]
            })),
            "member.session_clear_stall" => {
                if !self.authorized {
                    return Err(Refusal::new(
                        ErrorCode::NotAuthorized,
                        "only the organization owner may perform this session operation",
                        "Run as the organization owner.",
                    ));
                }
                Ok(session_view("idle", false))
            }
            "member.session_inspect" => {
                if self.recovery_required {
                    Ok(json!({
                        "session": session_view("recovery_required", true),
                        "accepted_commands_count": 0,
                        "spec_hash": "0123456789abcdef",
                        "presence": "unable_to_run",
                        "blocker": {
                            "kind": "recovery_required",
                            "reason": "wake interrupted twice"
                        }
                    }))
                } else {
                    Ok(json!({
                        "session": session_view("running", false),
                        "accepted_commands_count": 2,
                        "spec_hash": "0123456789abcdef",
                        "presence": "busy"
                    }))
                }
            }
            other => panic!("unexpected RPC `{other}`"),
        }
    }
}

#[test]
fn agentic_org_agent_clear_stall_runs_in_json_and_terminal_modes() {
    // 1. `--json` with @handle resolution.
    let (mut ctx, streams) = captured(
        Modes {
            json: true,
            ..Modes::default()
        },
        Terminal::piped(),
        &[],
    );
    let mut office = TransportOffice(OperatorStub::new(true, true));
    let prepared = prepare(
        &words(&["agent", "clear-stall", "--member", "@ui-eng"]),
        &mut ctx,
    )
    .unwrap();
    execute(prepared.forwarded, &mut ctx, &mut office).unwrap();
    let env: Value = serde_json::from_str(&streams.stdout.text()).unwrap();
    assert_eq!(env["ok"], true);
    assert_eq!(env["data"]["employee_id"], AGENT_ID);
    assert_eq!(env["data"]["recovery_required"], false);
    assert_eq!(office.0.calls[0].0, "who");
    assert_eq!(office.0.calls[1].0, "member.session_clear_stall");
    assert!(org_proto::is_uuid_v7(
        office.0.calls[1].1["command_id"].as_str().unwrap()
    ));

    // 2. Terminal detail card with UUID + explicit --idempotency-key.
    let (mut ctx, streams) = captured(Modes::default(), tty(Some(100)), &[("NO_COLOR", "1")]);
    let mut office = TransportOffice(OperatorStub::new(true, true));
    let prepared = prepare(
        &words(&[
            "agent",
            "clear-stall",
            "--member",
            AGENT_ID,
            "--idempotency-key",
            EXPLICIT_KEY,
        ]),
        &mut ctx,
    )
    .unwrap();
    execute(prepared.forwarded, &mut ctx, &mut office).unwrap();
    let rendered = streams.stdout.text();
    assert!(
        rendered.contains(AGENT_ID) && rendered.contains("idle"),
        "{rendered}"
    );
    assert_eq!(office.0.calls.len(), 1);
    assert_eq!(
        office.0.calls[0].1,
        json!({ "command_id": EXPLICIT_KEY, "employee_id": AGENT_ID })
    );

    // 3. Non-owner refusal propagates as `office::not_authorized` exit 1.
    let (mut ctx, _streams) = captured(Modes::default(), tty(Some(100)), &[("NO_COLOR", "1")]);
    let mut office = TransportOffice(OperatorStub::new(false, true));
    let prepared = prepare(
        &words(&["agent", "clear-stall", "--member", "@ui-eng"]),
        &mut ctx,
    )
    .unwrap();
    let err = execute(prepared.forwarded, &mut ctx, &mut office).unwrap_err();
    assert_eq!(err.code(), "office::not_authorized");
    assert_eq!(err.exit_code(), 1);
}

#[test]
fn agentic_org_inspect_shows_next_action_on_recovery_required_and_omits_when_healthy() {
    // 1. `agent inspect` on recovery_required renders `next_action` on TTY.
    let (mut ctx, streams) = captured(Modes::default(), tty(Some(120)), &[("NO_COLOR", "1")]);
    let mut office = TransportOffice(OperatorStub::new(true, true));
    let prepared = prepare(
        &words(&["agent", "inspect", "--member", "@ui-eng"]),
        &mut ctx,
    )
    .unwrap();
    execute(prepared.forwarded, &mut ctx, &mut office).unwrap();
    let shown = streams.stdout.text();
    assert!(
        shown.contains("agentic-org agent clear-stall --member @ui-eng"),
        "expected next_action in agent inspect output:\n{shown}"
    );

    // 2. `session inspect` on recovery_required includes `next_action` in `--json`.
    let (mut ctx, streams) = captured(
        Modes {
            json: true,
            ..Modes::default()
        },
        Terminal::piped(),
        &[],
    );
    let mut office = TransportOffice(OperatorStub::new(true, true));
    let prepared = prepare(
        &words(&["session", "inspect", "--employee-id", AGENT_ID]),
        &mut ctx,
    )
    .unwrap();
    execute(prepared.forwarded, &mut ctx, &mut office).unwrap();
    let env: Value = serde_json::from_str(&streams.stdout.text()).unwrap();
    assert!(env["data"]["next_action"]
        .as_str()
        .unwrap()
        .contains(&format!(
            "agentic-org agent clear-stall --member {AGENT_ID}"
        )));

    // 3. Healthy `agent inspect` omits `next_action`.
    let (mut ctx, streams) = captured(
        Modes {
            json: true,
            ..Modes::default()
        },
        Terminal::piped(),
        &[],
    );
    let mut office = TransportOffice(OperatorStub::new(true, false));
    let prepared = prepare(
        &words(&["agent", "inspect", "--member", "@ui-eng"]),
        &mut ctx,
    )
    .unwrap();
    execute(prepared.forwarded, &mut ctx, &mut office).unwrap();
    let env: Value = serde_json::from_str(&streams.stdout.text()).unwrap();
    assert!(env["data"].get("next_action").is_none());
}
