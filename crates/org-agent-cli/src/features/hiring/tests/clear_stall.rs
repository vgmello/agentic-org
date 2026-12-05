//! `agent clear-stall` and `next_action` on `recovery_required` (`T-A417` / `TASK-410`).

use org_command::Refusal;
use org_proto::ErrorCode;
use serde_json::{json, Value};

use crate::runtime::transport::{OfficeTransport, TransportOffice};

const AGENT_ID: &str = "0193a5c0-0000-7000-8000-000000000051";
const OWNER_ID: &str = "0193a5c0-0000-7000-8000-000000000002";
const OFFICE_ID: &str = "0193a5c0-0000-7000-8000-000000000001";
const EXPLICIT_KEY: &str = "0193a5c0-0000-7000-8000-000000000777";

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn envelope(out: &org_command::Output) -> Value {
    serde_json::from_str(&out.stdout)
        .unwrap_or_else(|e| panic!("invalid JSON: {e}: {}", out.stdout))
}

fn session_view(state: &str, recovery_required: bool, stall_locked: bool) -> Value {
    json!({
        "employee_id": AGENT_ID,
        "office_id": OFFICE_ID,
        "state": state,
        "private_home": "/tmp/agent/home",
        "same_user_isolation_notice": "same-user notice",
        "permission_preset": "autonomous_sandboxed",
        "sandbox_enabled": true,
        "consecutive_stalls": 0,
        "stall_locked": stall_locked,
        "recovery_required": recovery_required,
        "usage": {
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_read_tokens": 0,
            "subagent_invocations": 0
        }
    })
}

fn agent_card(handle: Option<&str>, presence: &str) -> Value {
    let mut card = json!({
        "id": AGENT_ID,
        "name": "UI Engineer",
        "kind": "agent",
        "owner": false,
        "agent_status": "active",
        "role_title": "UI Engineer",
        "presence": presence,
        "revision": 3,
        "teams": []
    });
    if let Some(h) = handle {
        card["handle"] = json!(h);
    }
    card
}

struct StubOffice {
    calls: Vec<(String, Value)>,
    clear_stall_authorized: bool,
    agent_handle: Option<String>,
    agent_presence: String,
    inspect_response: Result<Value, Refusal>,
}

impl StubOffice {
    fn new() -> Self {
        Self {
            calls: Vec::new(),
            clear_stall_authorized: true,
            agent_handle: Some("ui-eng".into()),
            agent_presence: "unable_to_run".into(),
            inspect_response: Ok(json!({
                "session": session_view("recovery_required", true, false),
                "accepted_commands_count": 0,
                "spec_hash": "0123456789abcdef",
                "presence": "unable_to_run",
                "blocker": {
                    "kind": "recovery_required",
                    "reason": "wake interrupted twice"
                }
            })),
        }
    }
}

impl OfficeTransport for StubOffice {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
        self.calls.push((method.to_owned(), params.clone()));
        match method {
            "who" => {
                let target = params["member"].as_str().unwrap_or("");
                if matches!(target, "@ui-eng" | "ui-eng") || target == AGENT_ID {
                    Ok(json!({
                        "members": [agent_card(self.agent_handle.as_deref(), &self.agent_presence)]
                    }))
                } else if matches!(target, "owner" | "@owner") {
                    Ok(json!({
                        "members": [{
                            "id": OWNER_ID,
                            "name": "Owner",
                            "handle": "owner",
                            "kind": "person",
                            "owner": true,
                            "presence": "online",
                            "revision": 1,
                            "teams": []
                        }]
                    }))
                } else {
                    Ok(json!({ "members": [] }))
                }
            }
            "member.session_clear_stall" => {
                if !self.clear_stall_authorized {
                    return Err(Refusal::new(
                        ErrorCode::NotAuthorized,
                        "only the organization owner may perform this session operation",
                        "Run as the organization owner.",
                    ));
                }
                Ok(session_view("idle", false, false))
            }
            "member.session_inspect" => self.inspect_response.clone(),
            other => panic!("unexpected RPC `{other}` with {params}"),
        }
    }
}

#[test]
fn clear_stall_resolves_handle_and_uuid_and_sends_uuidv7_command_id() {
    // 1. @handle resolution via `who`, with generated UUIDv7 `command_id`.
    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "clear-stall", "--member", "@ui-eng"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env = envelope(&out);
    assert_eq!(env["ok"], true);
    assert_eq!(env["meta"]["ack"], "committed");
    assert_eq!(env["data"]["employee_id"], AGENT_ID);
    assert_eq!(env["data"]["state"], "idle");
    assert_eq!(env["data"]["recovery_required"], false);
    assert_eq!(env["data"]["stall_locked"], false);

    assert_eq!(office.0.calls.len(), 2);
    assert_eq!(office.0.calls[0].0, "who");
    assert_eq!(office.0.calls[0].1, json!({ "member": "@ui-eng" }));
    assert_eq!(office.0.calls[1].0, "member.session_clear_stall");
    assert_eq!(office.0.calls[1].1["employee_id"], AGENT_ID);
    let generated_cmd_id = office.0.calls[1].1["command_id"]
        .as_str()
        .expect("command_id string");
    assert!(
        org_proto::is_uuid_v7(generated_cmd_id),
        "generated command_id must be UUIDv7: {generated_cmd_id}"
    );

    // 2. Direct UUIDv7 skips `who` and preserves explicit `--idempotency-key`.
    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agent-os",
        &words(&[
            "agent",
            "clear-stall",
            "--member",
            AGENT_ID,
            "--idempotency-key",
            EXPLICIT_KEY,
        ]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(office.0.calls.len(), 1, "UUIDv7 must skip `who`");
    assert_eq!(office.0.calls[0].0, "member.session_clear_stall");
    assert_eq!(
        office.0.calls[0].1,
        json!({
            "command_id": EXPLICIT_KEY,
            "employee_id": AGENT_ID
        })
    );
    let env = envelope(&out);
    assert_eq!(env["meta"]["operation_id"], EXPLICIT_KEY);
}

#[test]
fn clear_stall_preserves_owner_only_not_authorized_and_rejects_bad_targets() {
    for program in ["agent-os", "agentic-org"] {
        let mut stub = StubOffice::new();
        stub.clear_stall_authorized = false;
        let mut office = TransportOffice(stub);
        let out = crate::execute_with_office(
            program,
            &words(&["agent", "clear-stall", "--member", "@ui-eng"]),
            &mut office,
        );
        assert_eq!(out.exit_code, 1, "{program}: {}", out.stdout);
        let env = envelope(&out);
        assert_eq!(env["ok"], false);
        assert_eq!(env["error"]["code"], "not_authorized");
    }

    // Person target fails locally without sending `member.session_clear_stall`.
    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "clear-stall", "--member", "owner"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 1, "{}", out.stdout);
    assert_eq!(envelope(&out)["error"]["code"], "invalid_request");
    assert_eq!(office.0.calls.len(), 1);
    assert_eq!(office.0.calls[0].0, "who");

    // Unknown handle fails with `not_found`.
    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "clear-stall", "--member", "@nobody"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 1, "{}", out.stdout);
    assert_eq!(envelope(&out)["error"]["code"], "not_found");

    // `--durable` is refused because `clear-stall` is `Ack::Committed`.
    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "clear-stall", "--member", "@ui-eng", "--durable"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 1, "{}", out.stdout);
    assert_eq!(envelope(&out)["error"]["code"], "unsupported");
    assert!(office.0.calls.is_empty());
}

#[test]
fn session_inspect_includes_next_action_only_when_recovery_required() {
    // 1. Both session.recovery_required == true and blocker.kind == recovery_required.
    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["session", "inspect", "--employee-id", AGENT_ID]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env = envelope(&out);
    let next = env["data"]["next_action"]
        .as_str()
        .expect("next_action on recovery_required");
    assert!(
        next.contains(&format!(
            "agentic-org agent clear-stall --member {AGENT_ID}"
        )),
        "unexpected next_action: {next}"
    );

    // 2. blocker.kind == recovery_required alone also triggers next_action.
    let mut stub = StubOffice::new();
    stub.inspect_response = Ok(json!({
        "session": session_view("recovery_required", false, false),
        "accepted_commands_count": 0,
        "spec_hash": "0123456789abcdef",
        "presence": "unable_to_run",
        "blocker": {
            "kind": "recovery_required",
            "reason": "restart loop"
        }
    }));
    let mut office = TransportOffice(stub);
    let out = crate::execute_with_office("agent-os", &words(&["session", "inspect"]), &mut office);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert!(envelope(&out)["data"]["next_action"]
        .as_str()
        .unwrap()
        .contains(&format!(
            "agentic-org agent clear-stall --member {AGENT_ID}"
        )));

    // 3. Healthy session omits next_action.
    let mut stub = StubOffice::new();
    stub.inspect_response = Ok(json!({
        "session": session_view("running", false, false),
        "accepted_commands_count": 4,
        "spec_hash": "0123456789abcdef",
        "presence": "busy"
    }));
    let mut office = TransportOffice(stub);
    let out = crate::execute_with_office("agent-os", &words(&["session", "inspect"]), &mut office);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert!(
        envelope(&out)["data"].get("next_action").is_none(),
        "healthy session inspect must omit next_action: {}",
        out.stdout
    );

    // 4. Stall-locked (not recovery_required) omits next_action.
    let mut stub = StubOffice::new();
    stub.inspect_response = Ok(json!({
        "session": session_view("stall_locked", false, true),
        "accepted_commands_count": 0,
        "spec_hash": "0123456789abcdef",
        "presence": "unable_to_run",
        "blocker": { "kind": "stall" }
    }));
    let mut office = TransportOffice(stub);
    let out = crate::execute_with_office("agent-os", &words(&["session", "inspect"]), &mut office);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert!(envelope(&out)["data"].get("next_action").is_none());
}

#[test]
fn agent_inspect_includes_next_action_on_recovery_required_and_omits_when_healthy() {
    // 1. Agent in recovery_required with handle -> next_action targets @handle.
    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "inspect", "--member", "@ui-eng"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env = envelope(&out);
    let next = env["data"]["next_action"]
        .as_str()
        .expect("agent inspect must include next_action on recovery_required");
    assert!(
        next.contains("agentic-org agent clear-stall --member @ui-eng"),
        "unexpected next_action: {next}"
    );
    assert_eq!(office.0.calls.len(), 2);
    assert_eq!(office.0.calls[0].0, "who");
    assert_eq!(office.0.calls[1].0, "member.session_inspect");
    assert_eq!(office.0.calls[1].1, json!({ "employee_id": AGENT_ID }));

    // 2. Agent in recovery_required without handle -> next_action falls back to UUID.
    let mut stub = StubOffice::new();
    stub.agent_handle = None;
    let mut office = TransportOffice(stub);
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "inspect", "--member", AGENT_ID]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert!(envelope(&out)["data"]["next_action"]
        .as_str()
        .unwrap()
        .contains(&format!(
            "agentic-org agent clear-stall --member {AGENT_ID}"
        )));

    // 3. Healthy agent makes no extra `member.session_inspect` call and omits next_action.
    let mut stub = StubOffice::new();
    stub.agent_presence = "available".into();
    let mut office = TransportOffice(stub);
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "inspect", "--member", "@ui-eng"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert!(envelope(&out)["data"].get("next_action").is_none());
    assert_eq!(
        office.0.calls.len(),
        1,
        "healthy agent inspect must not call member.session_inspect"
    );

    // 4. `unable_to_run` with non-recovery blocker omits next_action.
    let mut stub = StubOffice::new();
    stub.inspect_response = Ok(json!({
        "session": session_view("stall_locked", false, true),
        "accepted_commands_count": 0,
        "spec_hash": "0123456789abcdef",
        "presence": "unable_to_run",
        "blocker": { "kind": "stall" }
    }));
    let mut office = TransportOffice(stub);
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "inspect", "--member", "@ui-eng"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert!(envelope(&out)["data"].get("next_action").is_none());

    // 5. Non-owner peer where `member.session_inspect` returns NotAuthorized still gets the card.
    let mut stub = StubOffice::new();
    stub.inspect_response = Err(Refusal::new(
        ErrorCode::NotAuthorized,
        "not authorized",
        "owner only",
    ));
    let mut office = TransportOffice(stub);
    let out = crate::execute_with_office(
        "agent-os",
        &words(&["agent", "inspect", "--member", "@ui-eng"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(envelope(&out)["data"]["id"], AGENT_ID);
    assert!(envelope(&out)["data"].get("next_action").is_none());
}

#[test]
fn agent_inspect_returns_revision_and_missing_if_match_names_read_command() {
    // 1. `agent inspect --json` exposes the integer `revision` required by `offboard`/`update`.
    let mut stub = StubOffice::new();
    stub.agent_presence = "available".into();
    let mut office = TransportOffice(stub);
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["agent", "inspect", "--member", "@ui-eng", "--json"]),
        &mut office,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env = envelope(&out);
    assert_eq!(env["data"]["revision"], 3, "{env}");

    // 2. Omitting `--if-match` on `agent offboard` / `agent update` / `member rename` / `team decide-limit`
    // refuses with exit code 2 and names the exact read command for that program.
    for (program, line, expected_read) in [
        (
            "agentic-org",
            &["agent", "offboard", "--member", AGENT_ID][..],
            "`agentic-org agent inspect`",
        ),
        (
            "agentic-org",
            &["agent", "update", "--member", AGENT_ID, "--name", "Renamed"][..],
            "`agentic-org agent inspect`",
        ),
        (
            "agent-os",
            &["agent", "offboard", "--member", AGENT_ID][..],
            "`agent-os agent inspect`",
        ),
        (
            "agentic-org",
            &["member", "rename", "--member", AGENT_ID, "--handle", "vega"][..],
            "`agentic-org agent inspect` or `agentic-org person inspect`",
        ),
        (
            "agentic-org",
            &["team", "decide-limit", "--request", AGENT_ID, "--approve"][..],
            "`agentic-org team limit-requests`",
        ),
    ] {
        let mut office = TransportOffice(StubOffice::new());
        let out = crate::execute_with_office(program, &words(line), &mut office);
        assert_eq!(out.exit_code, 2, "{program} {line:?}: {}", out.stdout);
        assert!(
            office.0.calls.is_empty(),
            "{program} {line:?} called office"
        );
        let env = envelope(&out);
        assert_eq!(env["error"]["code"], "invalid_request");
        let hint = env["error"]["hint"].as_str().unwrap();
        assert!(
            hint.contains(expected_read),
            "{program} {line:?}: expected `{expected_read}` in hint: {hint}"
        );
    }

    // 3. Runtime `require_if_match` on `IfMatch::Optional` commands (`hr hire --id ...` and
    // `checklist check --section ... --index ...`) names the matching read command without
    // hardcoding the wrong binary name.
    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agentic-org",
        &words(&["hr", "hire", "--id", AGENT_ID]),
        &mut office,
    );
    assert_eq!(out.exit_code, 1, "{}", out.stdout);
    assert!(office.0.calls.is_empty());
    let hint = envelope(&out)["error"]["hint"].as_str().unwrap().to_owned();
    assert!(
        hint.contains("`hr inspect`") && !hint.contains("agent-os"),
        "agentic-org hr hire --id without --if-match must name `hr inspect` without agent-os: {hint}"
    );

    let mut office = TransportOffice(StubOffice::new());
    let out = crate::execute_with_office(
        "agent-os",
        &words(&[
            "checklist",
            "check",
            "--task",
            "T-A1",
            "--section",
            "work",
            "--index",
            "1",
        ]),
        &mut office,
    );
    assert_eq!(out.exit_code, 1, "{}", out.stdout);
    assert!(office.0.calls.is_empty());
    let hint = envelope(&out)["error"]["hint"].as_str().unwrap().to_owned();
    assert!(
        hint.contains("`checklist list`"),
        "checklist check --section --index without --if-match must name `checklist list`: {hint}"
    );
}
