use std::path::PathBuf;

use org_proto::msg::MsgBind;
use org_proto::ErrorCode;
use serde_json::Value;

use super::BoundOffice;
use crate::runtime::binding::Binding;
use crate::runtime::transport::TransportOffice;

#[test]
fn unknown_or_malformed_selected_office_refuses_immediately() {
    let office = BoundOffice::new(Binding {
        socket: None,
        office_id: Some("not-a-uuidv7".into()),
        runtime_dir: Some(PathBuf::from("/tmp")),
        session_token: Some("token".into()),
        agent_id: None,
        external_state: None,
        ..Binding::default()
    });
    let err = office.connect_client().err().expect("refused");
    assert_eq!(err.code, ErrorCode::InvalidRequest);
    assert!(err.message.contains("not-a-uuidv7"), "{}", err.message);

    let dir = tempfile::tempdir().unwrap();
    let missing_id = "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071ff";
    let missing = BoundOffice::new(Binding {
        socket: None,
        office_id: Some(missing_id.into()),
        runtime_dir: Some(dir.path().to_path_buf()),
        session_token: Some("token".into()),
        agent_id: None,
        external_state: None,
        ..Binding::default()
    });
    let err = missing.connect_client().err().expect("refused");
    assert_eq!(err.code, ErrorCode::NotFound);
    assert!(err.message.contains(missing_id), "{}", err.message);
}

#[test]
fn bound_office_propagates_per_call_waiting_messages_without_stale_leaks() {
    use std::io::BufReader;
    use std::os::unix::net::UnixListener;

    use org_proto::msg::MsgBindResult;
    use org_proto::{frame, Request as WireRequest, Response as WireResponse};
    use serde_json::json;

    let dir = tempfile::Builder::new().prefix("oac-wm").tempdir().unwrap();
    let sock = dir.path().join("office.sock");
    let listener = UnixListener::bind(&sock).unwrap();

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());

        // 1. `msg.bind` returns a non-zero waiting_messages hint that must NOT leak.
        let bind_req: WireRequest = frame::read_message(&mut reader).unwrap().unwrap();
        assert_eq!(bind_req.method, "msg.bind");
        let bind_resp = WireResponse::ok::<MsgBind>(
            bind_req.id,
            &MsgBindResult {
                member_id: Some("0193a5c0-0000-7000-8000-000000000003".into()),
                office_id: "0193a5c0-0000-7000-8000-000000000001".into(),
            },
        )
        .unwrap()
        .with_waiting_messages(99);
        frame::write_message(&mut stream, &bind_resp).unwrap();

        // 2. First command RPC returns `waiting_messages: Some(4)`.
        let req1: WireRequest = frame::read_message(&mut reader).unwrap().unwrap();
        assert_eq!(req1.method, "budget.agent_own");
        let resp1 = WireResponse {
            id: req1.id,
            outcome: org_proto::Outcome::Result(json!({
                "agent_id": "0193a5c0-0000-7000-8000-000000000003"
            })),
            waiting_messages: None,
        }
        .with_waiting_messages(4);
        frame::write_message(&mut stream, &resp1).unwrap();

        // 3. Second command RPC returns `waiting_messages: None`.
        let req2: WireRequest = frame::read_message(&mut reader).unwrap().unwrap();
        assert_eq!(req2.method, "budget.agent_own");
        let resp2 = WireResponse {
            id: req2.id,
            outcome: org_proto::Outcome::Result(json!({
                "agent_id": "0193a5c0-0000-7000-8000-000000000003"
            })),
            waiting_messages: None,
        };
        frame::write_message(&mut stream, &resp2).unwrap();
    });

    let mut office = BoundOffice::new(Binding {
        socket: Some(sock),
        office_id: None,
        runtime_dir: None,
        session_token: Some("tok-123".into()),
        agent_id: Some("0193a5c0-0000-7000-8000-000000000003".into()),
        external_state: None,
        ..Binding::default()
    });
    office.ensure_connected().unwrap();
    assert_eq!(office.waiting_messages, None);

    let args: Vec<String> = ["budget", "status", "--format", "json"]
        .into_iter()
        .map(str::to_owned)
        .collect();

    let first = crate::execute_with_office("agent-os", &args, &mut TransportOffice(&mut office));
    assert_eq!(first.exit_code, 0, "{}", first.stdout);
    let first_json: Value = serde_json::from_str(&first.stdout).unwrap();
    assert_eq!(first_json["meta"]["waiting_messages"], 4);

    let second = crate::execute_with_office("agent-os", &args, &mut TransportOffice(&mut office));
    assert_eq!(second.exit_code, 0, "{}", second.stdout);
    let second_json: Value = serde_json::from_str(&second.stdout).unwrap();
    assert!(second_json["meta"].get("waiting_messages").is_none());

    drop(office);
    server.join().unwrap();
}

#[test]
fn bound_office_refreshes_workspace_connector_on_not_bound_and_fails_closed_on_revoke() {
    use std::io::BufReader;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use org_client::Client;
    use org_command::Refusal;
    use org_proto::{frame, ApiError, Request as WireRequest, Response as WireResponse};
    use serde_json::json;

    use crate::runtime::binding::map_connect_error;
    use crate::runtime::transport::OfficeTransport;

    let dir = tempfile::Builder::new().prefix("oac-rf").tempdir().unwrap();
    let sock_path = dir.path().join("office.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    // Fake office: connection #1 answers `msg.wait` with `NotBound` (simulating 1h fast-token
    // expiry on a long-lived `msg watch` connection); connection #2 succeeds.
    let server = std::thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let req: WireRequest = frame::read_message(&mut reader).unwrap().unwrap();
            assert_eq!(req.method, "msg.wait");
            let resp = if attempt == 0 {
                WireResponse::error(
                    req.id,
                    ApiError::new(
                        ErrorCode::NotBound,
                        "this connection's member binding was revoked",
                    ),
                )
            } else {
                WireResponse::ok::<org_proto::msg::MsgWait>(
                    req.id,
                    &org_proto::msg::MsgWaitResult { message: None },
                )
                .unwrap()
            };
            frame::write_message(&mut stream, &resp).unwrap();
        }
    });

    static CONNECTS: AtomicUsize = AtomicUsize::new(0);
    fn fake_refresh_connector(binding: &mut Binding) -> Result<Client, Refusal> {
        let n = CONNECTS.fetch_add(1, Ordering::SeqCst);
        if n < 2 {
            let sock = binding.socket.as_deref().expect("socket set");
            Client::connect(sock).map_err(|e| map_connect_error(e, None, Some(sock)))
        } else {
            Err(Refusal::new(
                ErrorCode::NotAuthorized,
                "External lease expired or revoked.",
                "Run `agent-os login --as @<handle>` again.",
            ))
        }
    }

    let binding = Binding {
        socket: Some(sock_path),
        external_state: Some(dir.path().to_path_buf()),
        ..Binding::default()
    };
    let mut office = BoundOffice::new(binding).with_workspace_connector(fake_refresh_connector);

    // First call gets `NotBound` on connection #1, transparently refreshes via connector
    // (connection #2), and returns `Ok`.
    let out = office
        .call_method_with_timeout(
            "msg.wait",
            json!({"timeout_ms": 1000, "after_seq": 0}),
            Duration::from_secs(5),
        )
        .unwrap();
    assert_eq!(out, json!({}));
    assert_eq!(CONNECTS.load(Ordering::SeqCst), 2);
    server.join().unwrap();

    // When the cached connection dies and the workspace connector refuses (lease revoked),
    // `BoundOffice` fails closed immediately with `NotAuthorized`.
    office.client = None;
    let err = office
        .call_method_with_timeout(
            "msg.wait",
            json!({"timeout_ms": 1000, "after_seq": 0}),
            Duration::from_secs(5),
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotAuthorized);
    assert_eq!(CONNECTS.load(Ordering::SeqCst), 3);
}
