//! End-to-end local `host.sock` auth unification tests (`TASK-462`):
//!
//! Proves across real `agentic-org` child processes against a verified local `host.sock` fixture
//! (with `session.local` refusing authless bypass) that:
//! 1. Non-interactive unauthenticated host-admin commands fail closed (exit 4) naming
//!    `agentic-org sign-in` without creating any approval link.
//! 2. `agentic-org sign-in` completes one browser approval and persists a private `0600` local
//!    CLI session token (`cli.session.create`).
//! 3. Consecutive host-admin commands (`provider create` -> `provider enroll` -> `org list` ->
//!    `office list`) reuse that single saved session via `cli.session.resume` with zero extra
//!    browser approvals, while ending their ephemeral per-command handles on exit.
//! 4. Revoked/expired local sessions fail closed (exit 4) with `agentic-org sign-in` guidance
//!    and remove the stale local entry.
//! 5. `agentic-org logout` revokes the local session on `host.sock` (`cli.session.revoke`) and
//!    removes the local session file.

#![cfg(debug_assertions)]

mod support;

use std::collections::HashSet;
use std::fs;
use std::io::{BufReader, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use org_host_control::ops::HOST_SOCK_MARKER;
use org_host_setup::fixture::registered_account;
use org_proto::frame::{read_message, write_message};
use org_proto::{ApiError, ErrorCode, Outcome, Request, Response};
use serde_json::{json, Value};

const ORG_ID: &str = "0193a5c0-0000-7000-8000-000000000102";
const OFFICE_ID: &str = "0193a5c0-0000-7000-8000-000000000103";
const EMPLOYEE_ID: &str = "0193a5c0-0000-7000-8000-000000000104";
const CONN_ID: &str = "0193a5c0-0000-7000-8000-000000000110";
const PROFILE_ID: &str = "0193a5c0-0000-7000-8000-000000000111";
const LOGIN_ID: &str = "0193a5c0-0000-7000-8000-000000000112";
const ACCOUNT_ID: &str = "0193a5c0-0000-7000-8000-000000000113";

struct MockHostState {
    instance_id: String,
    approval_creates: AtomicUsize,
    session_creates: AtomicUsize,
    session_resumes: AtomicUsize,
    session_revokes: AtomicUsize,
    session_ends: AtomicUsize,
    next_token: AtomicUsize,
    active_tokens: Mutex<HashSet<String>>,
    stop: AtomicBool,
}

impl MockHostState {
    fn new(instance_id: String) -> Arc<Self> {
        Arc::new(Self {
            instance_id,
            approval_creates: AtomicUsize::new(0),
            session_creates: AtomicUsize::new(0),
            session_resumes: AtomicUsize::new(0),
            session_revokes: AtomicUsize::new(0),
            session_ends: AtomicUsize::new(0),
            next_token: AtomicUsize::new(1),
            active_tokens: Mutex::new(HashSet::new()),
            stop: AtomicBool::new(false),
        })
    }

    fn revoke_all(&self) {
        self.active_tokens.lock().unwrap().clear();
    }
}

fn ok(id: u64, value: Value) -> Response {
    Response {
        id,
        outcome: Outcome::Result(value),
    }
}

fn err(id: u64, code: ErrorCode, message: &str) -> Response {
    Response {
        id,
        outcome: Outcome::Error(ApiError::new(code, message)),
    }
}

fn conn_view() -> Value {
    json!({
        "id": CONN_ID,
        "revision": 1,
        "key": "codex-local",
        "name": "Codex Local",
        "provider_type": "openai",
        "auth_mode": "api_key",
        "runtime_driver": "codex",
        "enabled": true,
        "archived": false,
        "max_concurrent_turns": 2,
        "created_at": "2026-12-05T00:00:00Z",
        "updated_at": "2026-12-05T00:00:00Z"
    })
}

fn serve_office_channel(stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream);
    while let Ok(Some(req)) = read_message::<Request>(&mut reader) {
        let reply = match req.method.as_str() {
            "hello" => ok(
                req.id,
                json!({
                    "api": 1,
                    "role": "hq",
                    "office_id": OFFICE_ID,
                    "org_id": ORG_ID,
                }),
            ),
            "provider.connection.create" => ok(
                req.id,
                json!({
                    "connection_id": CONN_ID,
                    "default_profile_id": PROFILE_ID,
                    "revision": 1,
                    "generation": 1,
                }),
            ),
            "provider.connection.list" => ok(req.id, json!({"connections": [conn_view()]})),
            "provider.enrollment.start" => ok(
                req.id,
                json!({
                    "login_id": LOGIN_ID,
                    "connection_id": CONN_ID,
                    "provider": "openai",
                    "state": "awaiting_user",
                    "expires_at": "2030-01-01T00:10:00Z",
                }),
            ),
            "provider.enrollment.submit" => {
                assert_eq!(req.params["code"], "sk-local-test-secret");
                ok(
                    req.id,
                    json!({
                        "login_id": LOGIN_ID,
                        "connection_id": CONN_ID,
                        "provider": "openai",
                        "state": "completed",
                        "expires_at": "2030-01-01T00:10:00Z",
                    }),
                )
            }
            "provider.credential.status" => ok(
                req.id,
                json!({
                    "connection_id": CONN_ID,
                    "office_id": OFFICE_ID,
                    "enrolled": true,
                    "enrolled_at": "2026-12-05T00:01:00Z",
                    "account_hint": "sk-...cret",
                }),
            ),
            other => err(
                req.id,
                ErrorCode::NotFound,
                &format!("unexpected office method {other}"),
            ),
        };
        if write_message(reader.get_mut(), &reply).is_err() {
            break;
        }
    }
}

fn serve_host_connection(stream: UnixStream, state: Arc<MockHostState>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream);
    let mut active_handle: Option<String> = None;

    while let Ok(Some(req)) = read_message::<Request>(&mut reader) {
        let mut send_channel: Option<UnixStream> = None;
        let reply = match req.method.as_str() {
            "hello" => ok(
                req.id,
                json!({
                    "api": 1,
                    "instance_id": state.instance_id,
                    "mode": "registered",
                    "capabilities": [],
                }),
            ),
            "session.local" => err(
                req.id,
                ErrorCode::NotAuthorized,
                "local authless sign-in is disabled on this fixture",
            ),
            "cli.approval.create" => {
                state.approval_creates.fetch_add(1, Ordering::SeqCst);
                ok(
                    req.id,
                    json!({
                        "approval_id": "appr-1",
                        "url": "https://hq.internal/cli-approve#fake-link-token",
                        "expires_at_ms": 1_900_000_000_000u64,
                    }),
                )
            }
            "cli.approval.poll" => {
                let handle = format!("sess_{:032}", state.next_token.fetch_add(1, Ordering::SeqCst));
                active_handle = Some(handle.clone());
                ok(
                    req.id,
                    json!({
                        "status": "approved",
                        "session": handle,
                        "account": ACCOUNT_ID,
                        "orgs": [{
                            "org_id": ORG_ID,
                            "employee_id": EMPLOYEE_ID,
                            "office_ids": [OFFICE_ID],
                        }],
                        "idle_expires_at": "2030-01-01T00:00:00Z",
                    }),
                )
            }
            "cli.session.create" => {
                let session = req.params["session"].as_str().unwrap_or("");
                if active_handle.as_deref() == Some(session) {
                    state.session_creates.fetch_add(1, Ordering::SeqCst);
                    let token = format!(
                        "clitok_{:032}",
                        state.next_token.fetch_add(1, Ordering::SeqCst)
                    );
                    state.active_tokens.lock().unwrap().insert(token.clone());
                    ok(
                        req.id,
                        json!({
                            "token": token,
                            "account": ACCOUNT_ID,
                            "idle_expires_at_ms": 1_900_000_000_000u64,
                        }),
                    )
                } else {
                    err(req.id, ErrorCode::NotAuthorized, "not authorized")
                }
            }
            "cli.session.resume" => {
                state.session_resumes.fetch_add(1, Ordering::SeqCst);
                let token = req.params["token"].as_str().unwrap_or("");
                if state.active_tokens.lock().unwrap().contains(token) {
                    let handle = format!("sess_{:032}", state.next_token.fetch_add(1, Ordering::SeqCst));
                    active_handle = Some(handle.clone());
                    ok(
                        req.id,
                        json!({
                            "session": handle,
                            "account": ACCOUNT_ID,
                            "orgs": [{
                                "org_id": ORG_ID,
                                "employee_id": EMPLOYEE_ID,
                                "office_ids": [OFFICE_ID],
                            }],
                            "idle_expires_at": "2030-01-01T00:00:00Z",
                        }),
                    )
                } else {
                    err(req.id, ErrorCode::NotAuthorized, "session revoked or expired")
                }
            }
            "cli.session.revoke" => {
                state.session_revokes.fetch_add(1, Ordering::SeqCst);
                if let Some(token) = req.params["token"].as_str() {
                    state.active_tokens.lock().unwrap().remove(token);
                }
                ok(req.id, json!({}))
            }
            "session.end" => {
                state.session_ends.fetch_add(1, Ordering::SeqCst);
                active_handle = None;
                ok(req.id, json!({}))
            }
            "organization.list" => {
                let session = req.params["session"].as_str().unwrap_or("");
                if active_handle.as_deref() == Some(session) {
                    ok(
                        req.id,
                        json!({
                            "organizations": [{
                                "id": ORG_ID,
                                "name": "Acme Local",
                                "slug": "acme-local",
                                "created_at": "2026-12-05T00:00:00Z",
                                "employee_id": EMPLOYEE_ID,
                                "offices": [{
                                    "id": OFFICE_ID,
                                    "organization_id": ORG_ID,
                                    "name": "HQ",
                                    "role": "hq",
                                    "host": "hq.internal",
                                    "status": "active",
                                }],
                                "recovery": "acknowledged",
                            }],
                            "creating": [],
                        }),
                    )
                } else {
                    err(req.id, ErrorCode::NotAuthorized, "not authorized")
                }
            }
            "office.list" => {
                let session = req.params["session"].as_str().unwrap_or("");
                if active_handle.as_deref() == Some(session) {
                    ok(
                        req.id,
                        json!({
                            "offices": [{
                                "id": OFFICE_ID,
                                "organization_id": ORG_ID,
                                "name": "HQ",
                                "role": "hq",
                                "host": "hq.internal",
                                "status": "active",
                            }],
                        }),
                    )
                } else {
                    err(req.id, ErrorCode::NotAuthorized, "not authorized")
                }
            }
            "office.open_channel" => {
                let session = req.params["session"].as_str().unwrap_or("");
                if active_handle.as_deref() == Some(session) {
                    let (server_end, client_end) = UnixStream::pair().unwrap();
                    thread::spawn(move || serve_office_channel(server_end));
                    send_channel = Some(client_end);
                    ok(req.id, json!({"channel_id": "chan-1"}))
                } else {
                    err(req.id, ErrorCode::NotAuthorized, "not authorized")
                }
            }
            "fds.received" => ok(req.id, json!({})),
            "session.grant" => {
                let session = req.params["session"].as_str().unwrap_or("");
                if active_handle.as_deref() == Some(session) {
                    ok(req.id, json!({"grant": "mock-signed-grant-token"}))
                } else {
                    err(req.id, ErrorCode::NotAuthorized, "not authorized")
                }
            }
            other => err(
                req.id,
                ErrorCode::NotFound,
                &format!("unexpected host method {other}"),
            ),
        };
        if write_message(reader.get_mut(), &reply).is_err() {
            break;
        }
        if let Some(client_end) = send_channel {
            let deadline = Instant::now() + Duration::from_secs(5);
            org_socket::rights::send(
                reader.get_ref().as_fd(),
                &[HOST_SOCK_MARKER],
                &[client_end.as_fd()],
                deadline,
            )
            .expect("send office channel fd");
        }
    }
}

fn spawn_mock_host(socket: &Path, state: Arc<MockHostState>) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(socket).unwrap();
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    thread::spawn(move || {
        while !state.stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    let st = Arc::clone(&state);
                    thread::spawn(move || serve_host_connection(stream, st));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    })
}

fn run_cli(
    base: &Path,
    config_dir: &Path,
    home_dir: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentic-org"))
        .args(args)
        .env_clear()
        .env("HOME", home_dir)
        .env("ORG_DEV_ACCOUNT_BASE", base)
        .env("AGENTIC_ORG_CONFIG_DIR", config_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    if let Some(data) = stdin_data {
        stdin.write_all(data.as_bytes()).unwrap();
    }
    drop(stdin);
    child.wait_with_output().unwrap()
}

fn ok_json(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "status={:?}\nstdout={}\nstderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid json ({e}): stdout={}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

#[test]
fn local_host_admin_commands_reuse_single_saved_sign_in_and_fail_closed_when_unauthenticated_or_revoked(
) {
    let dir = support::short_tempdir("au");
    let root = dir.path().canonicalize().unwrap();
    let base = root.join("a");
    let cfg = root.join("c");
    let home = root.join("u");
    for sub in [&base, &cfg, &home] {
        fs::DirBuilder::new().mode(0o700).create(sub).unwrap();
    }

    let account = registered_account(&base, Some("auth"), 48123).unwrap();
    let state = MockHostState::new(account.instance_id.clone());
    let server = spawn_mock_host(&account.host_socket(), Arc::clone(&state));

    // 1. Non-interactive host-admin call before sign-in fails closed (exit 4) naming
    //    `agentic-org sign-in`, without requesting any browser approval link.
    let unauth = run_cli(
        &base,
        &cfg,
        &home,
        &["--no-input", "--json", "provider", "list", "--name", "auth"],
        None,
    );
    assert_eq!(unauth.status.code(), Some(4));
    let unauth_text = format!(
        "{}{}",
        String::from_utf8_lossy(&unauth.stdout),
        String::from_utf8_lossy(&unauth.stderr)
    );
    assert!(unauth_text.contains("agentic-org sign-in"), "{unauth_text}");
    assert_eq!(state.approval_creates.load(Ordering::SeqCst), 0);

    // 2. Single `agentic-org sign-in` approves once and persists a private 0600 local session.
    let signed = ok_json(&run_cli(
        &base,
        &cfg,
        &home,
        &["--json", "sign-in", "--name", "auth"],
        None,
    ));
    assert_eq!(signed["account"], ACCOUNT_ID);
    assert_eq!(state.approval_creates.load(Ordering::SeqCst), 1);
    assert_eq!(state.session_creates.load(Ordering::SeqCst), 1);
    assert_eq!(state.session_ends.load(Ordering::SeqCst), 1);

    let session_dir = cfg.join(".agentic-org-cli");
    let session_file = session_dir.join("cli-local-session.json");
    assert_eq!(
        fs::metadata(&session_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&session_file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // 3. Consecutive host-admin commands (`provider create` -> `provider enroll` -> `org list`
    //    -> `office list`) all reuse the single saved sign-in across separate processes with
    //    ZERO extra browser approvals.
    let created = ok_json(&run_cli(
        &base,
        &cfg,
        &home,
        &[
            "--json",
            "provider",
            "create",
            "Codex Local",
            "--key",
            "codex-local",
            "--provider",
            "openai",
            "--runtime",
            "codex",
            "--auth-mode",
            "api_key",
            "--name",
            "auth",
        ],
        None,
    ));
    assert_eq!(created["connection_id"], CONN_ID);

    let enrolled_out = run_cli(
        &base,
        &cfg,
        &home,
        &[
            "--json",
            "provider",
            "enroll",
            "--connection",
            "codex-local",
            "--name",
            "auth",
        ],
        Some("sk-local-test-secret\n"),
    );
    let enrolled = ok_json(&enrolled_out);
    assert_eq!(enrolled["enrolled"], true);
    assert_eq!(enrolled["connection_key"], "codex-local");
    assert!(
        !String::from_utf8_lossy(&enrolled_out.stdout).contains("sk-local-test-secret")
            && !String::from_utf8_lossy(&enrolled_out.stderr).contains("sk-local-test-secret"),
        "credential secret must never appear in CLI output"
    );

    let orgs = ok_json(&run_cli(
        &base,
        &cfg,
        &home,
        &["--json", "org", "list", "--name", "auth"],
        None,
    ));
    assert_eq!(orgs["organizations"][0]["id"], ORG_ID);

    let offices = ok_json(&run_cli(
        &base,
        &cfg,
        &home,
        &["--json", "office", "list", "--name", "auth"],
        None,
    ));
    assert_eq!(offices["offices"][0]["id"], OFFICE_ID);

    assert_eq!(
        state.approval_creates.load(Ordering::SeqCst),
        1,
        "consecutive host-admin commands must reuse the single saved sign-in"
    );
    assert_eq!(state.session_resumes.load(Ordering::SeqCst), 4);
    assert_eq!(state.session_ends.load(Ordering::SeqCst), 5);

    // 4. Revoked/expired local session fails closed (exit 4) with `agentic-org sign-in` guidance
    //    and clears the stale local entry.
    state.revoke_all();
    let revoked = run_cli(
        &base,
        &cfg,
        &home,
        &["--json", "provider", "list", "--name", "auth"],
        None,
    );
    assert_eq!(revoked.status.code(), Some(4));
    let revoked_text = format!(
        "{}{}",
        String::from_utf8_lossy(&revoked.stdout),
        String::from_utf8_lossy(&revoked.stderr)
    );
    assert!(revoked_text.contains("agentic-org sign-in"), "{revoked_text}");
    assert!(
        !session_file.exists(),
        "stale local session file should be removed after revocation refusal"
    );

    // 5. Re-signing in and running `logout` revokes on host.sock and removes the saved file.
    ok_json(&run_cli(
        &base,
        &cfg,
        &home,
        &["--json", "sign-in", "--name", "auth"],
        None,
    ));
    assert!(session_file.exists());
    ok_json(&run_cli(&base, &cfg, &home, &["--json", "logout"], None));
    assert!(!session_file.exists());
    assert_eq!(state.session_revokes.load(Ordering::SeqCst), 1);

    state.stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}
