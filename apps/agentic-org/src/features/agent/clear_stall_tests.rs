//! Tests for `agentic-org agent clear-stall --member <@handle|id>`.

use org_cli_shell::context::testing::{captured, tty};
use org_cli_shell::context::Modes;
use org_cli_shell::terminal::Terminal;
use org_command::Refusal;
use serde_json::{json, Value};

use super::*;

struct FakeTransport {
    calls: Vec<(String, Value)>,
    reply: Value,
}

impl OfficeTransport for FakeTransport {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
        self.calls.push((method.to_owned(), params));
        Ok(self.reply.clone())
    }
}

#[test]
fn clear_stall_sends_member_and_command_id_and_reports_the_result() {
    ClearStallArgs::try_parse_from(["agentic-org agent clear-stall"]).unwrap_err();
    let mut transport = FakeTransport {
        calls: Vec::new(),
        reply: json!({"recovery_required": false, "stall_locked": false}),
    };
    let (mut ctx, out) = captured(Modes::default(), tty(Some(120)), &[("NO_COLOR", "1")]);
    execute("@ada", &mut transport, &mut ctx).unwrap();
    let (method, params) = &transport.calls[0];
    assert_eq!(method, "member.session_clear_stall");
    assert_eq!(params["employee_id"], "@ada");
    assert!(params["command_id"]
        .as_str()
        .unwrap()
        .starts_with("clear-stall-"));
    assert!(
        out.stderr.text().contains("Cleared"),
        "{}",
        out.stderr.text()
    );

    let (mut ctx, out) = captured(
        Modes {
            json: true,
            ..Modes::default()
        },
        Terminal::piped(),
        &[],
    );
    execute("@ada", &mut transport, &mut ctx).unwrap();
    let parsed: Value = serde_json::from_str(&out.stdout.text()).unwrap();
    assert_eq!(parsed["recovery_required"], false);
}
