use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::Parser;
use org_cli_shell::context::{ExecutionContext, Modes, OutputFormat};
use org_cli_shell::error::CliDiagnostic;
use org_cli_shell::terminal::Terminal;
use org_proto::github::{
    AccountView, GitHubConnectionDisconnect, GitHubConnectionDisconnectResult,
    GitHubConnectionError, GitHubConnectionStart, GitHubConnectionStartResult,
    GitHubConnectionState, GitHubConnectionStatus, PendingDeviceFlow,
    GITHUB_APPLICATIONS_SETTINGS_URL, GITHUB_APP_INSTALL_URL,
};
use org_proto::Call as _;
use serde_json::Value;

use super::{connect, disconnect, status, GitHubRpcClient, GithubCommand};
use crate::cli::{Cli, TopCommand};
use crate::error::CliError;

struct FakeRpcClient {
    calls: Vec<(String, Value)>,
    replies: VecDeque<Result<Value, CliError>>,
}

impl FakeRpcClient {
    fn new(replies: Vec<Result<Value, CliError>>) -> Self {
        Self {
            calls: Vec::new(),
            replies: replies.into(),
        }
    }
}

impl GitHubRpcClient for FakeRpcClient {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, CliError> {
        self.calls.push((method.to_owned(), params));
        self.replies
            .pop_front()
            .unwrap_or_else(|| Err(CliError::failed("test::empty", "unexpected RPC call")))
    }
}

#[derive(Clone, Default)]
struct SharedBuf(Arc<Mutex<Vec<u8>>>);

impl SharedBuf {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl io::Write for SharedBuf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn buffered_ctx_with_err(modes: Modes) -> (ExecutionContext, SharedBuf, SharedBuf) {
    buffered_ctx_on(modes, false)
}

/// `stdout_tty: true` resolves the plain table format; a piped stdout resolves TSV.
fn buffered_ctx_on(modes: Modes, stdout_tty: bool) -> (ExecutionContext, SharedBuf, SharedBuf) {
    let terminal = Terminal {
        stdin_tty: false,
        stdout_tty,
        stderr_tty: false,
        width: Some(100),
    };
    let out = SharedBuf::default();
    let err = SharedBuf::default();
    let ctx = ExecutionContext::with_streams(
        modes,
        terminal,
        &|_| None,
        Box::new(out.clone()),
        Box::new(err.clone()),
    );
    (ctx, out, err)
}

fn buffered_ctx(modes: Modes) -> (ExecutionContext, SharedBuf) {
    let (ctx, out, _) = buffered_ctx_with_err(modes);
    (ctx, out)
}

#[test]
fn cli_parses_github_connect_status_and_disconnect_flags() {
    let cli = Cli::try_parse_from(["agentic-org", "github", "connect", "--no-wait", "--json"])
        .expect("parse connect");
    assert!(cli.global.json);
    match cli.command {
        Some(TopCommand::Github(args)) => match args.command {
            GithubCommand::Connect(c) => assert!(c.no_wait),
            other => panic!("expected Connect, got {other:?}"),
        },
        other => panic!("expected Github, got {other:?}"),
    }

    let cli =
        Cli::try_parse_from(["agentic-org", "github", "status", "--json"]).expect("parse status");
    assert!(cli.global.json);
    assert!(matches!(
        cli.command,
        Some(TopCommand::Github(args)) if matches!(args.command, GithubCommand::Status(_))
    ));

    let cli = Cli::try_parse_from([
        "agentic-org",
        "github",
        "disconnect",
        "--yes",
        "--dry-run",
        "--json",
    ])
    .expect("parse disconnect");
    assert!(cli.global.json);
    assert!(cli.global.dry_run);
    assert!(cli.modes().yes);
    assert!(matches!(
        cli.command,
        Some(TopCommand::Github(args)) if matches!(args.command, GithubCommand::Disconnect(_))
    ));
}

#[test]
fn connect_no_wait_prints_machine_account_instructions_and_app_install_url() {
    let start_res = GitHubConnectionStartResult {
        user_code: "ABCD-1234".into(),
        verification_uri: "https://github.com/login/device".into(),
        expires_at: "2026-12-05T12:15:00.000Z".into(),
        interval_secs: 5,
    };
    let text = connect::format_instructions(&start_res);
    assert!(text.contains("machine account"));
    assert!(text.contains("not your personal account"));
    assert!(text.contains("https://github.com/login/device"));
    assert!(text.contains("ABCD-1234"));
    assert!(text.contains(GITHUB_APP_INSTALL_URL));

    let mut fake = FakeRpcClient::new(vec![Ok(serde_json::to_value(&start_res).unwrap())]);
    let (mut ctx, out_buf) = buffered_ctx(Modes {
        json: true,
        ..Modes::default()
    });
    let mut slept = Vec::new();
    connect::run_with_client(true, &mut fake, &mut ctx, &mut |d| slept.push(d)).unwrap();
    assert!(slept.is_empty(), "--no-wait must not poll or sleep");
    assert_eq!(fake.calls.len(), 1);
    assert_eq!(fake.calls[0].0, GitHubConnectionStart::METHOD);
    let out: Value = serde_json::from_str(&out_buf.text()).unwrap();
    assert_eq!(out["state"], "pending");
    assert_eq!(out["user_code"], "ABCD-1234");
    assert_eq!(out["install_url"], GITHUB_APP_INSTALL_URL);
}

#[test]
fn connect_polls_every_interval_until_connected_and_exits_1_on_terminal_errors() {
    let start_res = GitHubConnectionStartResult {
        user_code: "EFGH-5678".into(),
        verification_uri: "https://github.com/login/device".into(),
        expires_at: "2026-12-05T12:15:00.000Z".into(),
        interval_secs: 5,
    };
    let pending_view = AccountView {
        state: GitHubConnectionState::Pending,
        login: None,
        connected_at: None,
        pending: Some(PendingDeviceFlow {
            user_code: "EFGH-5678".into(),
            verification_uri: "https://github.com/login/device".into(),
            expires_at: "2026-12-05T12:15:00.000Z".into(),
        }),
        last_error: None,
    };
    let connected_view = AccountView {
        state: GitHubConnectionState::Connected,
        login: Some("acme-agents".into()),
        connected_at: Some("2026-12-05T12:01:00.000Z".into()),
        pending: None,
        last_error: None,
    };

    let mut fake = FakeRpcClient::new(vec![
        Ok(serde_json::to_value(&start_res).unwrap()),
        Ok(serde_json::to_value(&pending_view).unwrap()),
        Ok(serde_json::to_value(&connected_view).unwrap()),
    ]);
    let (mut ctx, out_buf, err_buf) = buffered_ctx_with_err(Modes {
        json: true,
        ..Modes::default()
    });
    let mut slept = Vec::new();
    connect::run_with_client(false, &mut fake, &mut ctx, &mut |d| slept.push(d)).unwrap();
    assert_eq!(slept, vec![Duration::from_secs(5), Duration::from_secs(5)]);
    assert_eq!(fake.calls[0].0, GitHubConnectionStart::METHOD);
    assert_eq!(fake.calls[1].0, GitHubConnectionStatus::METHOD);
    assert_eq!(fake.calls[2].0, GitHubConnectionStatus::METHOD);
    let out: Value = serde_json::from_str(&out_buf.text()).unwrap();
    assert_eq!(out["state"], "connected");
    assert_eq!(out["login"], "acme-agents");
    let err_text = err_buf.text();
    assert!(err_text.contains("EFGH-5678"));
    assert!(err_text.contains("https://github.com/login/device"));
    assert!(err_text.contains("Waiting for GitHub authorization..."));

    for term_err in [
        GitHubConnectionError::Expired,
        GitHubConnectionError::Denied,
        GitHubConnectionError::Failed,
    ] {
        let mut fake = FakeRpcClient::new(vec![
            Ok(serde_json::to_value(&start_res).unwrap()),
            Ok(serde_json::to_value(AccountView {
                state: GitHubConnectionState::Disconnected,
                login: None,
                connected_at: None,
                pending: None,
                last_error: Some(term_err),
            })
            .unwrap()),
        ]);
        let (mut ctx, _) = buffered_ctx(Modes::default());
        let err = connect::run_with_client(false, &mut fake, &mut ctx, &mut |_| {}).unwrap_err();
        assert_eq!(
            err.exit_code(),
            1,
            "terminal error {term_err:?} must exit 1"
        );
    }
}

#[test]
fn status_and_disconnect_format_json_and_enforce_confirmation_and_dry_run() {
    let mut fake = FakeRpcClient::new(vec![Ok(serde_json::to_value(AccountView {
        state: GitHubConnectionState::Connected,
        login: Some("acme-agents".into()),
        connected_at: Some("2026-12-05T12:01:00.000Z".into()),
        pending: None,
        last_error: None,
    })
    .unwrap())]);
    let (mut ctx, out_buf) = buffered_ctx(Modes {
        json: true,
        ..Modes::default()
    });
    status::run_with_client(&mut fake, &mut ctx).unwrap();
    let out: Value = serde_json::from_str(&out_buf.text()).unwrap();
    assert_eq!(out["state"], "connected");
    assert_eq!(out["login"], "acme-agents");

    // --dry-run does not proceed to RPC.
    let (mut dry_ctx, _) = buffered_ctx(Modes {
        dry_run: true,
        json: true,
        ..Modes::default()
    });
    let plan = serde_json::json!({"action": "github_disconnect"});
    assert!(!disconnect::confirm_or_dry_run(&mut dry_ctx, &plan).unwrap());

    // Without --yes in non-interactive mode, confirmation fails with exit 2.
    let (mut no_yes_ctx, _) = buffered_ctx(Modes::default());
    let err = disconnect::confirm_or_dry_run(&mut no_yes_ctx, &plan).unwrap_err();
    assert_eq!(err.exit_code(), 2);

    // With --yes, disconnect executes and prints the GitHub settings revocation URL.
    let (mut yes_ctx, disc_out_buf) = buffered_ctx(Modes {
        yes: true,
        json: true,
        ..Modes::default()
    });
    assert!(disconnect::confirm_or_dry_run(&mut yes_ctx, &plan).unwrap());
    let mut disc_fake = FakeRpcClient::new(vec![Ok(serde_json::to_value(
        GitHubConnectionDisconnectResult {
            account: AccountView {
                state: GitHubConnectionState::Disconnected,
                login: None,
                connected_at: None,
                pending: None,
                last_error: None,
            },
            revoke_note: format!(
                "Revoke at {GITHUB_APPLICATIONS_SETTINGS_URL} as the machine account."
            ),
        },
    )
    .unwrap())]);
    disconnect::run_with_client(&mut disc_fake, &mut yes_ctx).unwrap();
    assert_eq!(disc_fake.calls[0].0, GitHubConnectionDisconnect::METHOD);
    let disc_out: Value = serde_json::from_str(&disc_out_buf.text()).unwrap();
    assert_eq!(disc_out["state"], "disconnected");
    assert!(disc_out["revoke_note"]
        .as_str()
        .unwrap()
        .contains(GITHUB_APPLICATIONS_SETTINGS_URL));
}

#[test]
fn connect_rotation_failure_exits_1_with_still_connected_message() {
    let start_res = GitHubConnectionStartResult {
        user_code: "ROT-9999".into(),
        verification_uri: "https://github.com/login/device".into(),
        expires_at: "2026-12-05T12:15:00.000Z".into(),
        interval_secs: 5,
    };
    for (term_err, kind) in [
        (GitHubConnectionError::Expired, "expired"),
        (GitHubConnectionError::Denied, "denied"),
        (GitHubConnectionError::Failed, "failed"),
    ] {
        let mut fake = FakeRpcClient::new(vec![
            Ok(serde_json::to_value(&start_res).unwrap()),
            Ok(serde_json::to_value(AccountView {
                state: GitHubConnectionState::Connected,
                login: Some("old-agent".into()),
                connected_at: Some("2026-12-05T10:00:00.000Z".into()),
                pending: None,
                last_error: Some(term_err),
            })
            .unwrap()),
        ]);
        let (mut ctx, out_buf, _) = buffered_ctx_with_err(Modes {
            json: true,
            ..Modes::default()
        });
        let err = connect::run_with_client(false, &mut fake, &mut ctx, &mut |_| {}).unwrap_err();
        assert_eq!(err.exit_code(), 1);
        assert_eq!(
            err.to_string(),
            format!("new sign-in {kind}; still connected as @old-agent")
        );
        assert!(
            out_buf.text().is_empty(),
            "failed rotation must not print a Connected success payload on stdout"
        );
    }
}

#[test]
fn connect_sanitizes_instructions_on_execution_context_streams() {
    let start_res = GitHubConnectionStartResult {
        user_code: "\u{1b}[31mEVIL-1234".into(),
        verification_uri: "https://github.com/login/device".into(),
        expires_at: "2026-12-05T12:15:00.000Z".into(),
        interval_secs: 5,
    };
    let connected_view = AccountView {
        state: GitHubConnectionState::Connected,
        login: Some("acme-agents".into()),
        connected_at: Some("2026-12-05T12:01:00.000Z".into()),
        pending: None,
        last_error: None,
    };

    // Under --json, instructions go through ctx's stderr stream, sanitized.
    let mut fake_json = FakeRpcClient::new(vec![
        Ok(serde_json::to_value(&start_res).unwrap()),
        Ok(serde_json::to_value(&connected_view).unwrap()),
    ]);
    let (mut ctx, out_buf, err_buf) = buffered_ctx_with_err(Modes {
        json: true,
        ..Modes::default()
    });
    connect::run_with_client(false, &mut fake_json, &mut ctx, &mut |_| {}).unwrap();
    let err_text = err_buf.text();
    assert!(err_text.contains("\\u{1b}[31mEVIL-1234"));
    assert!(!err_text.contains('\u{1b}'));
    let out: Value = serde_json::from_str(&out_buf.text()).unwrap();
    assert_eq!(out["state"], "connected");

    // In plain text mode, instructions go through ctx's stdout stream, sanitized.
    let mut fake_plain = FakeRpcClient::new(vec![
        Ok(serde_json::to_value(&start_res).unwrap()),
        Ok(serde_json::to_value(&connected_view).unwrap()),
    ]);
    let (mut ctx, out_buf, _) = buffered_ctx_on(Modes::default(), true);
    connect::run_with_client(false, &mut fake_plain, &mut ctx, &mut |_| {}).unwrap();
    let out_text = out_buf.text();
    assert!(out_text.contains("\\u{1b}[31mEVIL-1234"));
    // A TTY may colour the final table; only the injected escape must never reach it raw.
    assert!(!out_text.contains("\u{1b}[31mEVIL"));

    // Piped stdout (TSV) and YAML are structured too: the prompt goes to stderr and stdout
    // carries only the final view.
    for modes in [
        Modes::default(),
        Modes {
            format: Some(OutputFormat::Yaml),
            ..Modes::default()
        },
    ] {
        let mut fake = FakeRpcClient::new(vec![
            Ok(serde_json::to_value(&start_res).unwrap()),
            Ok(serde_json::to_value(&connected_view).unwrap()),
        ]);
        let (mut ctx, out_buf, err_buf) = buffered_ctx_on(modes, false);
        connect::run_with_client(false, &mut fake, &mut ctx, &mut |_| {}).unwrap();
        assert!(err_buf.text().contains("EVIL-1234"));
        assert!(!out_buf.text().contains("EVIL-1234"));
    }
}
