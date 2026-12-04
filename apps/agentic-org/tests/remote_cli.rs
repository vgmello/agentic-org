//! End-to-end native CLI contract against a loopback web API fixture, with no host socket.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const INSTANCE: &str = "0193a5c0-0000-7000-8000-000000000001";
const ORG: &str = "0193a5c0-0000-7000-8000-000000000002";
const OFFICE: &str = "0193a5c0-0000-7000-8000-000000000003";
const EMPLOYEE: &str = "0193a5c0-0000-7000-8000-000000000004";
const SENDER: &str = "0193a5c0-0000-7000-8000-000000000005";
const COOKIE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn cli(dir: &Path, args: &[&str], password: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentic-org"))
        .args(args)
        .env("AGENTIC_ORG_CONFIG_DIR", dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Some(password) = password {
        input.write_all(password.as_bytes()).unwrap();
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn successful(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn recv(listener: &TcpListener, origin: &str, signed: bool) -> (TcpStream, String, Value) {
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut headers = std::collections::BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    assert_eq!(headers["host"], origin.trim_start_matches("http://"));
    assert_eq!(headers["origin"], origin);
    assert_eq!(headers["content-type"], "application/json");
    if signed {
        assert_eq!(
            headers["cookie"],
            format!("org_session_{}={COOKIE}", INSTANCE.replace('-', ""))
        );
        assert_eq!(headers["x-org-session-proof"], "ab".repeat(32));
    }
    let len = headers
        .get("content-length")
        .map_or(0, |v| v.parse::<usize>().unwrap());
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes).unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (stream, first, body)
}

fn respond(mut stream: TcpStream, value: Value, extra: &str) {
    let body = json!({"result": value}).to_string();
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}", body.len()).unwrap();
}

fn view() -> Value {
    json!({"instance_id": INSTANCE,"account":{"id":"account","login":"alex"},"admin":false,"organizations":[{"org_id":ORG,"employee_id":EMPLOYEE,"office_ids":[OFFICE]}],"server_time_ms":1794312000000u64,"idle_expires_at":"2030-01-01T00:00:00.000Z"})
}

fn event(stream: &mut TcpStream, frame: Value) {
    let data = format!("event: frame\ndata: {frame}\n\n");
    write!(stream, "{:x}\r\n{data}\r\n", data.len()).unwrap();
    stream.flush().unwrap();
}

#[test]
fn sign_in_saved_command_sse_watch_and_logout_without_host_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server_origin = origin.clone();
    let server = std::thread::spawn(move || {
        let (stream, path, body) = recv(&listener, &server_origin, false);
        assert!(path.starts_with("POST /api/v1/session/sign-in "));
        assert_eq!(body["login"], "alex");
        assert_eq!(body["password"], "test-password");
        let mut result = view();
        result["proof"] = json!("ab".repeat(32));
        respond(
            stream,
            result,
            &format!(
                "Set-Cookie: org_session_{}={COOKIE}; HttpOnly; Path=/api/v1\r\n",
                INSTANCE.replace('-', "")
            ),
        );
        let (stream, path, body) = recv(&listener, &server_origin, true);
        assert!(path.starts_with("POST /api/v1/cli/command "));
        assert_eq!(body["method"], "who");
        assert_eq!(body["org_id"], ORG);
        assert_eq!(body["office_id"], OFFICE);
        respond(stream, json!({"members": []}), "");
        let (stream, path, _) = recv(&listener, &server_origin, true);
        assert!(path.starts_with("GET /api/v1/session "));
        respond(stream, view(), "");
        let (mut push, path, body) = recv(&listener, &server_origin, true);
        assert!(path.starts_with("POST /api/v1/events/stream "));
        let scope =
            json!({"kind":"office", "instance_id": INSTANCE,"org_id":ORG,"office_id":OFFICE});
        assert_eq!(body["subscriptions"][0]["scope"], scope);
        assert_eq!(body["subscriptions"][0]["feed"], "messaging");
        write!(push, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
        event(
            &mut push,
            json!({"type":"resync","scope":scope,"feed":"messaging","reason":"snapshot_required"}),
        );
        let (stream, _, body) = recv(&listener, &server_origin, true);
        assert_eq!(body["method"], "msg.inbox");
        respond(stream, json!({"headers": []}), "");
        let contents = "a".repeat(5000);
        let header = json!({"id":"msg-1","thread_id":"msg-1","from_member_id":SENDER,"from_display_name":"Sender","to_member_id":EMPLOYEE,"to_display_name":"Alex","kind":"msg","priority":"urgent","urgent":true,"created_at":"2026-12-04T08:00:00.000Z","body_bytes":contents.len(),"local_seq":4,"state":"unread"});
        event(
            &mut push,
            json!({"type":"change","scope":scope,"feed":"messaging","cursor":"msg:1:inc:4","event":"message.received","data":{"header": header}}),
        );
        let (stream, _, body) = recv(&listener, &server_origin, true);
        assert_eq!(body["method"], "msg.get");
        respond(
            stream,
            json!({"message":{"header":header,"body":contents}}),
            "",
        );
        // Leave the SSE connection open for the local coalescing timeout; no polling request.
        let (stream, path, _) = recv(&listener, &server_origin, true);
        assert!(path.starts_with("GET /api/v1/session "));
        drop(push);
        respond(stream, view(), "");
        let (mut revoked, path, _) = recv(&listener, &server_origin, true);
        assert!(path.starts_with("POST /api/v1/events/stream "));
        write!(revoked, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
        event(&mut revoked, json!({"type":"session_ended"}));
        drop(revoked);
        let (stream, path, _) = recv(&listener, &server_origin, true);
        assert!(path.starts_with("POST /api/v1/session/sign-out "));
        respond(stream, json!({}), "");
    });
    let dir = tempfile::tempdir().unwrap();
    // Explicitly exercise standard host/CI `umask 0022` permissions on AGENTIC_ORG_CONFIG_DIR.
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let sign_in = cli(
        dir.path(),
        &[
            "--json",
            "sign-in",
            "--server",
            &origin,
            "--login",
            "alex",
            "--password-stdin",
        ],
        Some("test-password\n"),
    );
    let _ = successful(&sign_in);
    let output = String::from_utf8_lossy(&sign_in.stdout);
    for secret in [COOKIE, "test-password", &"ab".repeat(32)] {
        assert!(!output.contains(secret));
    }
    assert_eq!(
        std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let session_dir = dir.path().join(".agentic-org-cli");
    assert_eq!(
        std::fs::metadata(&session_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let saved = session_dir.join("cli-remote-session.json");
    assert_eq!(
        std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777,
        0o600
    );
    successful(&cli(
        dir.path(),
        &["--server", &origin, "directory", "list", "--format", "json"],
        None,
    ));
    let start = Instant::now();
    let watch = successful(&cli(
        dir.path(),
        &[
            "msg",
            "watch",
            "--once",
            "--coalesce-ms",
            "50",
            "--format",
            "json",
            "--after-seq",
            "3",
            "--urgent-only",
        ],
        None,
    ));
    assert!(start.elapsed() < Duration::from_secs(1));
    let message = &watch["data"][0];
    assert_eq!(message["local_seq"], 4);
    assert_eq!(message["truncated"], true);
    assert_eq!(message["body"].as_str().unwrap().len(), 4096);
    let ended = cli(dir.path(), &["msg", "watch"], None);
    assert_eq!(ended.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&ended.stdout).contains("Remote session ended"));
    // World-readable private subdir or session file must still be refused fail-closed.
    std::fs::set_permissions(&session_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bad_dir = cli(
        dir.path(),
        &["--server", &origin, "directory", "list", "--format", "json"],
        None,
    );
    assert!(!bad_dir.status.success());
    assert!(
        String::from_utf8_lossy(&bad_dir.stderr)
            .contains("remote session directory must be private")
            || String::from_utf8_lossy(&bad_dir.stdout)
                .contains("remote session directory must be private")
    );
    std::fs::set_permissions(&session_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&saved, std::fs::Permissions::from_mode(0o644)).unwrap();
    let bad_file = cli(
        dir.path(),
        &["--server", &origin, "directory", "list", "--format", "json"],
        None,
    );
    assert!(!bad_file.status.success());
    assert!(
        String::from_utf8_lossy(&bad_file.stderr).contains("remote session file must be private")
            || String::from_utf8_lossy(&bad_file.stdout)
                .contains("remote session file must be private")
    );
    std::fs::set_permissions(&saved, std::fs::Permissions::from_mode(0o600)).unwrap();
    successful(&cli(dir.path(), &["--json", "logout"], None));
    assert!(!saved.exists());
    server.join().unwrap();
}
