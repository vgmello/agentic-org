use super::*;

#[test]
fn transcript_query_and_session_id_validation() {
    let parsed = parse_transcript_query(Some(
        "include_tool_calls=false&include_file_changes=0&include_subagents=true&cursor=25&limit=100",
    ))
    .ok()
    .expect("valid transcript query");
    assert_eq!(parsed.include_tool_calls, Some(false));
    assert_eq!(parsed.include_file_changes, Some(false));
    assert_eq!(parsed.include_subagents, Some(true));
    assert_eq!(parsed.cursor, Some(25));
    assert_eq!(parsed.limit, Some(100));

    assert!(parse_transcript_query(Some("unknown=1")).is_err());
    assert!(parse_transcript_query(Some("limit=0")).is_err());
    assert!(parse_transcript_query(Some("limit=5&limit=10")).is_err());
    assert!(parse_transcript_query(Some("include_tool_calls=maybe")).is_err());
    assert_eq!(parse_list_query(Some("limit=20")).ok(), Some(Some(20)));
    assert!(parse_list_query(Some("limit=0")).is_err());
    assert!(parse_list_query(Some("limit=1&limit=2")).is_err());

    assert!(valid_session_id("sess-0193a5c0_1.v1").is_ok());
    assert!(valid_session_id("..").is_err());
    assert!(valid_session_id("../etc").is_err());
    assert!(valid_session_id("a..b").is_err());
    assert!(valid_session_id("").is_err());
}

#[test]
fn turn_control_bodies_become_interrupt_and_steer_params_for_the_named_agent() {
    let op = "01a1c554-5200-7000-8000-000000000006";
    let agent = "0193a5c0-0000-7000-8000-000000000050";
    let route = |build: fn(CallerAuth, String, String) -> SessionRoute| {
        build(CallerAuth::LocalAuthless, "org".into(), agent.into())
    };
    let interrupt = calls::prepare(
        route(SessionRoute::Interrupt),
        format!(r#"{{"command_id":"{op}"}}"#).as_bytes(),
    );
    assert!(interrupt.is_ok());
    let steer = calls::prepare(
        route(SessionRoute::Steer),
        format!(r#"{{"command_id":"{op}","text":"Use staging"}}"#).as_bytes(),
    );
    assert!(steer.is_ok());
    for bad in [
        format!(r#"{{"command_id":"{op}","text":""}}"#),
        format!(r#"{{"command_id":"{op}","text":"\n\t "}}"#),
        format!(r#"{{"command_id":"{op}"}}"#),
        r#"{"text":"t"}"#.to_owned(),
    ] {
        assert!(
            calls::prepare(route(SessionRoute::Steer), bad.as_bytes()).is_err(),
            "{bad}"
        );
    }
    assert!(is_known_agent_action("interrupt") && is_known_agent_action("steer"));
}

#[test]
fn a_stop_without_command_id_names_the_field() {
    let route = SessionRoute::Stop(CallerAuth::LocalAuthless, "org".into(), "a".into());
    let Err(reply) = calls::prepare(route, br#"{"reason":"done"}"#) else {
        panic!("a stop without command_id is refused");
    };
    let body: serde_json::Value = serde_json::from_slice(reply.body_bytes()).unwrap();
    assert_eq!(body["error"]["field"], "operation_id", "{body}");
}

#[test]
fn provider_office_id_query_and_body_validation() {
    let op = "01a1c554-5200-7000-8000-000000000006";
    let conn = "0193a5c0-0000-7000-8000-000000000050";
    let sat_a = "0193a5c0-0000-7000-8000-000000000009";
    let sat_b = "0193a5c0-0000-7000-8000-00000000000a";

    assert_eq!(parse_optional_office_id_query(None).ok(), Some(None));
    assert_eq!(parse_optional_office_id_query(Some("")).ok(), Some(None));
    assert_eq!(
        parse_optional_office_id_query(Some(&format!("office_id={sat_a}"))).ok(),
        Some(Some(sat_a.to_owned()))
    );
    assert!(parse_optional_office_id_query(Some("office_id=../bad")).is_err());
    assert!(parse_optional_office_id_query(Some("office_id=")).is_err());
    assert!(parse_optional_office_id_query(Some("other=1")).is_err());
    assert!(
        parse_optional_office_id_query(Some(&format!("office_id={sat_a}&office_id={sat_b}")))
            .is_err()
    );

    // Matching query + body succeeds; conflicting query + body or invalid body fails closed.
    let ok_start = calls::prepare(
        SessionRoute::EnrollStart(
            CallerAuth::LocalAuthless,
            "org".into(),
            conn.into(),
            Some(sat_a.into()),
        ),
        format!(r#"{{"command_id":"{op}","office_id":"{sat_a}"}}"#).as_bytes(),
    );
    assert!(ok_start.is_ok());

    let conflict_start = calls::prepare(
        SessionRoute::EnrollStart(
            CallerAuth::LocalAuthless,
            "org".into(),
            conn.into(),
            Some(sat_a.into()),
        ),
        format!(r#"{{"command_id":"{op}","office_id":"{sat_b}"}}"#).as_bytes(),
    );
    assert!(conflict_start.is_err());

    let bad_body_office = calls::prepare(
        SessionRoute::CredentialRevoke(CallerAuth::LocalAuthless, "org".into(), conn.into(), None),
        format!(r#"{{"command_id":"{op}","office_id":"../escape"}}"#).as_bytes(),
    );
    assert!(bad_body_office.is_err());
}

mod http_forwarding_tests {
    use std::collections::VecDeque;
    use std::net::SocketAddr;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    use http_body_util::{BodyExt, Full};
    use hyper::{body::Bytes, header, Method, Request, StatusCode};
    use org_host_control::listen::{ListenMode, ListenOrigin};
    use org_host_control::organization::BrowserAuth;
    use serde_json::{json, Value};
    use zeroize::Zeroizing;

    use crate::api::SessionApi;
    use crate::assets::BuildFiles;
    use crate::event_hub::{EventBus, InMemoryEventBus};
    use crate::ingress::RequestAdmission;
    use crate::ports::{
        BoxFuture, ControlPayload, ControlPlaneTransport, Failure, OfficeCallOptions,
        OfficeFailure, OfficeTransport, RawReplyHook,
    };
    use crate::service::{ApiLimits, WebService};
    use crate::session::SessionCache;
    use crate::transport::PeerAddress;
    use crate::{Hsts, StaticUi};

    const ORIGIN: &str = "http://127.0.0.1:8080";
    const HOST: &str = "127.0.0.1:8080";
    const ORG_ID: &str = "0193a5c0-0000-7000-8000-000000000001";
    const HQ_ID: &str = "0193a5c0-0000-7000-8000-000000000002";
    const SAT_ID: &str = "0193a5c0-0000-7000-8000-000000000009";
    const CONN_ID: &str = "0193a5c0-0000-7000-8000-000000000044";
    const OP_ID: &str = "01a1c554-5200-7000-8000-000000000077";

    struct FakeHost;

    impl ControlPlaneTransport for FakeHost {
        fn instance(&self) -> &str {
            "01ARZ3NDEKTSV4RRFFQ69G5FAV"
        }
        fn generation(&self) -> u64 {
            1
        }
        fn live(&self) -> bool {
            true
        }
        fn close(&self) {}
        fn call_raw(
            &self,
            method: &'static str,
            _params_json: Zeroizing<Vec<u8>>,
            _hook: Option<RawReplyHook>,
        ) -> Result<ControlPayload, Failure> {
            let value = match method {
                "organization.list" => json!({
                    "organizations": [{
                        "id": ORG_ID,
                        "name": "Acme",
                        "slug": "acme",
                        "created_at": "2026-11-27T00:00:00.000Z",
                        "employee_id": "owner-1",
                        "offices": [{
                            "id": HQ_ID,
                            "organization_id": ORG_ID,
                            "name": "HQ",
                            "role": "hq",
                            "host": "This computer",
                            "status": "active"
                        }],
                        "recovery": "acknowledged"
                    }],
                    "creating": []
                }),
                other => panic!("unexpected host method `{other}`"),
            };
            ControlPayload::from_result(&value)
        }
        fn call_raw_async(
            &self,
            method: &'static str,
            params_json: Zeroizing<Vec<u8>>,
            hook: Option<RawReplyHook>,
        ) -> BoxFuture<'_, Result<ControlPayload, Failure>> {
            let res = self.call_raw(method, params_json, hook);
            Box::pin(async move { res })
        }
    }

    struct Recorded {
        office_id: String,
        method: &'static str,
        params: Value,
    }

    struct FakeOffice {
        replies: Mutex<VecDeque<Result<Value, OfficeFailure>>>,
        calls: Mutex<Vec<Recorded>>,
    }

    impl FakeOffice {
        fn new(replies: Vec<Result<Value, OfficeFailure>>) -> Self {
            Self {
                replies: Mutex::new(replies.into()),
                calls: Mutex::new(Vec::new()),
            }
        }
        fn take_calls(&self) -> Vec<Recorded> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }
    }

    impl OfficeTransport for FakeOffice {
        fn call_raw<'a>(
            &'a self,
            _auth: &'a BrowserAuth,
            office_id: &'a str,
            method: &'static str,
            params: Value,
            _options: OfficeCallOptions,
        ) -> BoxFuture<'a, Result<Value, OfficeFailure>> {
            self.calls.lock().unwrap().push(Recorded {
                office_id: office_id.to_owned(),
                method,
                params,
            });
            let reply = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(OfficeFailure::Transport));
            Box::pin(async move { reply })
        }
        fn dispatch_mutation_raw<'a>(
            &'a self,
            _auth: &'a BrowserAuth,
            _office_id: &'a str,
            _method: &'a str,
            _params: Value,
        ) -> BoxFuture<'a, Result<Option<Value>, OfficeFailure>> {
            Box::pin(async { Err(OfficeFailure::Transport) })
        }
    }

    fn build_service(office: Arc<FakeOffice>) -> WebService<SessionApi> {
        let origin = ListenOrigin::parse(ORIGIN).unwrap();
        let api = SessionApi::from_ports(
            Arc::new(FakeHost),
            office,
            Arc::new(InMemoryEventBus::default()),
            Arc::new(SessionCache::default()),
            &origin,
            ListenMode::HttpLoopback,
            Arc::new(AtomicBool::new(false)),
        );
        let files = BuildFiles::from_files([("index.html".into(), b"<script>0</script>".to_vec())])
            .unwrap();
        let ui = StaticUi::new(files, origin.clone(), Hsts::Off);
        WebService::new(ui, api, ApiLimits::default(), RequestAdmission::new(origin)).unwrap()
    }

    async fn send(
        svc: &WebService<SessionApi>,
        method: Method,
        path: &str,
        body: &str,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method.clone())
            .uri(path)
            .header(header::HOST, HOST);
        if method == Method::POST {
            builder = builder
                .header(header::ORIGIN, ORIGIN)
                .header(header::CONTENT_TYPE, "application/json");
        }
        let mut req = builder
            .body(Full::new(Bytes::from(body.to_owned())))
            .unwrap();
        req.extensions_mut().insert(PeerAddress(
            "127.0.0.1:51000".parse::<SocketAddr>().unwrap(),
        ));
        let resp = svc.handle(req).await;
        let status = resp.status();
        let raw = resp.into_body().collect().await.unwrap().to_bytes();
        let parsed = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        (status, parsed)
    }

    fn enroll_view(state: &str) -> Value {
        json!({
            "login_id": "login-1",
            "connection_id": CONN_ID,
            "provider": "anthropic",
            "state": state,
            "expires_at": "2026-12-05T06:00:00.000Z"
        })
    }

    fn cred_view(enrolled: bool) -> Value {
        json!({
            "connection_id": CONN_ID,
            "office_id": SAT_ID,
            "enrolled": enrolled
        })
    }

    #[tokio::test]
    async fn all_six_provider_enrollment_routes_forward_office_id_to_hq_and_reject_invalid() {
        let office = Arc::new(FakeOffice::new(vec![
            Ok(enroll_view("awaiting_code")),
            Ok(enroll_view("awaiting_code")),
            Ok(enroll_view("completed")),
            Ok(enroll_view("cancelled")),
            Ok(cred_view(true)),
            Ok(cred_view(false)),
            Ok(cred_view(false)),
        ]));
        let svc = build_service(Arc::clone(&office));
        let base = format!("/api/v1/organizations/{ORG_ID}/provider-connections/{CONN_ID}");

        // 1. POST enroll/start with body office_id.
        let (st, _) = send(
            &svc,
            Method::POST,
            &format!("{base}/enroll/start"),
            &format!(r#"{{"command_id":"{OP_ID}","provider":"anthropic","office_id":"{SAT_ID}"}}"#),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 2. GET enroll/{login_id}?office_id=<sat>.
        let (st, _) = send(
            &svc,
            Method::GET,
            &format!("{base}/enroll/login-1?office_id={SAT_ID}"),
            "",
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 3. POST enroll/{login_id}/submit?office_id=<sat>.
        let (st, _) = send(
            &svc,
            Method::POST,
            &format!("{base}/enroll/login-1/submit?office_id={SAT_ID}"),
            &format!(r#"{{"command_id":"{OP_ID}","code":"tok-123"}}"#),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 4. POST enroll/{login_id}/cancel with body office_id.
        let (st, _) = send(
            &svc,
            Method::POST,
            &format!("{base}/enroll/login-1/cancel"),
            &format!(r#"{{"command_id":"{OP_ID}","office_id":"{SAT_ID}"}}"#),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 5. GET credential?office_id=<sat>.
        let (st, body) = send(
            &svc,
            Method::GET,
            &format!("{base}/credential?office_id={SAT_ID}"),
            "",
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(body["data"]["office_id"], SAT_ID);

        // 6. POST credential/revoke?office_id=<sat>.
        let (st, _) = send(
            &svc,
            Method::POST,
            &format!("{base}/credential/revoke?office_id={SAT_ID}"),
            &format!(r#"{{"command_id":"{OP_ID}"}}"#),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 7. GET credential without office_id omits office_id (defaults to HQ).
        let (st, _) = send(&svc, Method::GET, &format!("{base}/credential"), "").await;
        assert_eq!(st, StatusCode::OK);

        // Verify every call went to HQ with the expected method and office_id param.
        let calls = office.take_calls();
        assert_eq!(calls.len(), 7);
        let expected_methods = [
            "provider.enrollment_start",
            "provider.enrollment_status",
            "provider.enrollment_submit",
            "provider.enrollment_cancel",
            "provider.credential_status",
            "provider.credential_revoke",
            "provider.credential_status",
        ];
        for (idx, (call, method)) in calls.iter().zip(expected_methods).enumerate() {
            assert_eq!(call.office_id, HQ_ID, "call #{idx} must route via HQ");
            assert_eq!(call.method, method);
            if idx < 6 {
                assert_eq!(call.params["office_id"], SAT_ID, "call #{idx} office_id");
            } else {
                assert!(call.params.get("office_id").is_none());
            }
        }

        // Invalid query/body office_id fails closed with 400 before hitting HQ.
        let (bad_q, _) = send(
            &svc,
            Method::GET,
            &format!("{base}/credential?office_id=../bad"),
            "",
        )
        .await;
        assert_eq!(bad_q, StatusCode::BAD_REQUEST);

        let (bad_unknown, _) =
            send(&svc, Method::GET, &format!("{base}/credential?other=1"), "").await;
        assert_eq!(bad_unknown, StatusCode::BAD_REQUEST);

        let (bad_conflict, _) = send(
            &svc,
            Method::POST,
            &format!("{base}/credential/revoke?office_id={SAT_ID}"),
            &format!(r#"{{"command_id":"{OP_ID}","office_id":"{HQ_ID}"}}"#),
        )
        .await;
        assert_eq!(bad_conflict, StatusCode::BAD_REQUEST);

        assert!(office.take_calls().is_empty());
    }
}
