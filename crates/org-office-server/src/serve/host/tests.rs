use super::*;
use std::path::Path;
use std::time::Duration;

fn context() -> HostChannel {
    let mut hello = HelloResult::host("test", "This computer")
        .with_instance_id("0190a5d2-7c3e-7a01-8b2c-3d4e5f607182");
    hello.api_version = 2;
    HostChannel {
        _channel_id: "opaque-channel".into(),
        _kind: org_office_launch::ChannelKind::Local,
        hello,
        _revocations: Arc::default(),
    }
}
fn exchange(
    peer: &mut std::io::BufReader<UnixStream>,
    method: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    frame::write_message(
        peer.get_mut(),
        &serde_json::json!({"id":1,"method":method,"params":params}),
    )
    .unwrap();
    frame::read_message(peer).unwrap().unwrap()
}
fn host_pair() -> (std::io::BufReader<UnixStream>, std::thread::JoinHandle<()>) {
    let (socket, peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let thread = std::thread::spawn(move || {
        let shared = super::super::tests::shared(Path::new("unused-office.sock"));
        serve(socket, &shared, context(), &Default::default());
    });
    (std::io::BufReader::new(peer), thread)
}
#[test]
fn host_hello_checks_both_range_edges_and_malformed_params_before_version_lock() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    for range in [
        serde_json::json!({"min":1,"max":1}),
        serde_json::json!({"min":3,"max":3}),
    ] {
        let (mut peer, thread) = host_pair();
        assert_eq!(
            exchange(&mut peer, "hello", serde_json::json!({"api":range}))["error"]["code"],
            "unsupported_version"
        );
        assert!(frame::read_line(&mut peer).unwrap().is_none());
        thread.join().unwrap();
    }
    let (mut peer, thread) = host_pair();
    assert_eq!(
        exchange(&mut peer, "hello", serde_json::json!({"api":[]}))["error"]["code"],
        "invalid_request"
    );
    assert_eq!(
        exchange(&mut peer, "work.list", serde_json::json!({}))["error"]["code"],
        "unsupported_version"
    );
    assert!(frame::read_line(&mut peer).unwrap().is_none());
    thread.join().unwrap();
    let (mut peer, thread) = host_pair();
    for range in [
        serde_json::json!({"min":1,"max":3}),
        serde_json::json!({"min":2,"max":2}),
    ] {
        let answer = exchange(&mut peer, "hello", serde_json::json!({"api":range}));
        assert_eq!(answer["result"]["api_version"], 2);
        assert_eq!(
            answer["result"]["instance_id"],
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f607182"
        );
    }
    assert_eq!(
        exchange(&mut peer, "hello", serde_json::json!({"api":null}))["error"]["code"],
        "unsupported_version"
    );
    assert!(frame::read_line(&mut peer).unwrap().is_none());
    thread.join().unwrap();
}

#[path = "tests/policy.rs"]
mod policy;

#[test]
fn held_poll_worker_answers_panicking_handler_and_serves_next_request() {
    let (writer, reader) = UnixStream::pair().unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let writer = Mutex::new(writer);
    let mut reader = std::io::BufReader::new(reader);
    std::thread::scope(|scope| {
        let mut pool = RequestPool::new("test-held-poll", 1, 1);
        let reply = |id, response: &Response| {
            send(&writer, id, response, Timing::default());
        };
        for id in [7, 8] {
            let request = serde_json::from_value(serde_json::json!({
                "id": id, "method": "chat.events_poll", "params": {"wait_ms": 1}
            }))
            .unwrap();
            pool.submit(scope, request, reply, |request| {
                assert_ne!(request.id, 7, "injected handler panic");
                Response::ok::<Hello>(request.id, &context().hello).unwrap()
            })
            .unwrap();
            let response = frame::read_message::<serde_json::Value>(&mut reader)
                .unwrap()
                .unwrap();
            assert_eq!(response["id"], id);
            if id == 7 {
                assert_eq!(response["error"]["code"], "storage_error");
            } else {
                assert_eq!(response["result"]["api_version"], 2);
            }
        }
    });
}
