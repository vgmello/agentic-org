//! Zero-Unix-socket BFF tests for `GET /api/v1/organizations/{org}/cli-runtimes` (`TASK-418`).

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use http_body_util::{BodyExt, Full};
use hyper::{body::Bytes, header, Method, Request, StatusCode};
use org_host_control::listen::{ListenMode, ListenOrigin};
use org_host_control::organization::BrowserAuth;
use org_proto::{ApiError, ErrorCode};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::api::SessionApi;
use crate::assets::BuildFiles;
use crate::event_hub::{EventBus, InMemoryEventBus};
use crate::ingress::RequestAdmission;
use crate::ports::{
    BoxFuture, ControlPayload, ControlPlaneTransport, Failure, OfficeCallOptions, OfficeFailure,
    OfficeTransport, RawReplyHook,
};
use crate::service::{ApiLimits, WebService};
use crate::session::{cookie::PROOF_HEADER, SessionCache};
use crate::transport::PeerAddress;
use crate::{Hsts, StaticUi};

const ORIGIN: &str = "http://127.0.0.1:8080";
const HOST: &str = "127.0.0.1:8080";
const INSTANCE: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
const ORG_ID: &str = "0193a5c0-0000-7000-8000-000000000001";
const FOREIGN_ORG_ID: &str = "0193a5c0-0000-7000-8000-0000000000ff";
const HQ_OFFICE_ID: &str = "0193a5c0-0000-7000-8000-000000000002";
const SAT_OFFICE_ID: &str = "0193a5c0-0000-7000-8000-000000000009";
const FOREIGN_OFFICE_ID: &str = "0193a5c0-0000-7000-8000-0000000000ee";
const SESSION_ID: &str = "sess-cli-runtimes-1";
const PEER: &str = "192.0.2.55:51000";

struct FakeControlPlane;

impl FakeControlPlane {
    fn handle(&self, method: &str) -> Result<Value, Failure> {
        match method {
            "session.sign_in" | "session.validate" => Ok(json!({
                "session_id": SESSION_ID,
                "account": {
                    "id": "acc-1",
                    "login": "owner",
                    "time_zone": "UTC",
                    "last_org_id": ORG_ID
                },
                "admin": true,
                "orgs": [{
                    "org_id": ORG_ID,
                    "employee_id": "owner-1",
                    "office_ids": [HQ_OFFICE_ID, SAT_OFFICE_ID]
                }],
                "server_time_ms": 1_794_312_000_000_u64,
                "idle_expires_at_ms": u64::MAX / 2
            })),
            "organization.list" => Ok(json!({
                "organizations": [{
                    "id": ORG_ID,
                    "name": "Acme",
                    "slug": "acme",
                    "created_at": "2026-11-27T00:00:00.000Z",
                    "employee_id": "owner-1",
                    "offices": [
                        {
                            "id": HQ_OFFICE_ID,
                            "organization_id": ORG_ID,
                            "name": "HQ",
                            "role": "hq",
                            "host": "This computer",
                            "status": "active"
                        },
                        {
                            "id": SAT_OFFICE_ID,
                            "organization_id": ORG_ID,
                            "name": "Berlin",
                            "role": "satellite",
                            "host": "berlin.local",
                            "status": "active"
                        }
                    ],
                    "recovery": "acknowledged"
                }],
                "creating": []
            })),
            other => panic!("unexpected host method `{other}`"),
        }
    }
}

impl ControlPlaneTransport for FakeControlPlane {
    fn instance(&self) -> &str {
        INSTANCE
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
        hook: Option<RawReplyHook>,
    ) -> Result<ControlPayload, Failure> {
        let payload = self
            .handle(method)
            .and_then(|v| ControlPayload::from_result(&v));
        if let Some(hook) = hook {
            match &payload {
                Ok(ControlPayload::Result(bytes)) => {
                    hook(&Ok(crate::ports::ControlPayloadRef::Result(bytes)));
                }
                Ok(ControlPayload::Frame { id, bytes }) => {
                    hook(&Ok(crate::ports::ControlPayloadRef::Frame {
                        id: *id,
                        bytes,
                    }));
                }
                Err(err) => hook(&Err(err.clone())),
            }
        }
        payload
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

struct RecordedCall {
    office_id: String,
    method: &'static str,
    params: Value,
    options: OfficeCallOptions,
}

struct FakeOffice {
    replies: Mutex<VecDeque<Result<Value, OfficeFailure>>>,
    calls: Mutex<Vec<RecordedCall>>,
}

impl FakeOffice {
    fn new(replies: Vec<Result<Value, OfficeFailure>>) -> Self {
        Self {
            replies: Mutex::new(replies.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn take_calls(&self) -> Vec<RecordedCall> {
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
        options: OfficeCallOptions,
    ) -> BoxFuture<'a, Result<Value, OfficeFailure>> {
        self.calls.lock().unwrap().push(RecordedCall {
            office_id: office_id.to_owned(),
            method,
            params,
            options,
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
    let host = Arc::new(FakeControlPlane);
    let events: Arc<dyn EventBus> = Arc::new(InMemoryEventBus::default());
    let cache = Arc::new(SessionCache::default());
    let api = SessionApi::from_ports(
        host as Arc<dyn ControlPlaneTransport>,
        office as Arc<dyn OfficeTransport>,
        events,
        cache,
        &origin,
        ListenMode::HttpLoopback,
        Arc::new(AtomicBool::new(true)),
    );
    let files =
        BuildFiles::from_files([("index.html".into(), b"<script>0</script>".to_vec())]).unwrap();
    let ui = StaticUi::new(files, origin.clone(), Hsts::Off);
    let admission = RequestAdmission::new(origin);
    WebService::new(ui, api, ApiLimits::default(), admission).unwrap()
}

struct Reply {
    status: StatusCode,
    body: Value,
    cookie: Option<String>,
}

async fn send(
    svc: &WebService<SessionApi>,
    method: Method,
    path: &str,
    body: &str,
    auth: Option<(&str, &str)>,
) -> Reply {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(path)
        .header(header::HOST, HOST);
    if matches!(method, Method::POST | Method::PATCH) {
        builder = builder
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json");
    }
    if let Some((cookie, proof)) = auth {
        builder = builder
            .header(header::COOKIE, cookie)
            .header(PROOF_HEADER, proof);
    }
    let mut req = builder
        .body(Full::new(Bytes::from(body.to_owned())))
        .unwrap();
    req.extensions_mut()
        .insert(PeerAddress(PEER.parse::<SocketAddr>().unwrap()));
    let resp = svc.respond(req).await;
    let status = resp.status();
    let cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).to_owned());
    let raw = resp.into_body().collect().await.unwrap().to_bytes();
    let parsed = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    Reply {
        status,
        body: parsed,
        cookie,
    }
}

async fn sign_in(svc: &WebService<SessionApi>) -> (String, String) {
    let r = send(
        svc,
        Method::POST,
        "/api/v1/session/sign-in",
        r#"{"login":"owner","password":"correct-horse-battery-staple"}"#,
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let cookie = r.cookie.expect("set-cookie");
    let proof = r.body["result"]["proof"]
        .as_str()
        .expect("proof")
        .to_owned();
    (cookie, proof)
}

#[test]
fn cli_runtimes_route_enforces_auth_office_scope_query_validation_and_forwarding() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let hq_payload = json!({
            "office_id": HQ_OFFICE_ID,
            "runtimes": [{
                "runtime_id": "claude",
                "display_name": "Claude Code",
                "binary_name": "claude",
                "protocol": "stream_json",
                "provider_type": "anthropic",
                "installed": true,
                "binary_path": "/usr/local/bin/claude"
            }]
        });
        let sat_payload = json!({
            "office_id": SAT_OFFICE_ID,
            "runtimes": [{
                "runtime_id": "codex",
                "display_name": "Codex CLI",
                "binary_name": "codex",
                "protocol": "app_server",
                "provider_type": "openai",
                "installed": true,
                "binary_path": "/home/agents/.local/bin/codex"
            }]
        });

        let office = Arc::new(FakeOffice::new(vec![
            Ok(hq_payload.clone()),
            // Stale grant retry on satellite query: first NotAuthorized triggers revalidate + retry.
            Err(OfficeFailure::Refused(ApiError::new(
                ErrorCode::NotAuthorized,
                "stale grant",
            ))),
            Ok(sat_payload.clone()),
        ]));
        let svc = build_service(Arc::clone(&office));
        let base = format!("/api/v1/organizations/{ORG_ID}/cli-runtimes");

        // 1. Unauthenticated caller fails 401 without calling office.
        let unauth = send(&svc, Method::GET, &base, "", None).await;
        assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);
        assert!(office.take_calls().is_empty());

        let (cookie, proof) = sign_in(&svc).await;
        let auth = Some((cookie.as_str(), proof.as_str()));

        // 2. Non-GET method and non-empty GET body fail 400.
        let post_resp = send(&svc, Method::POST, &base, "{}", auth).await;
        assert_eq!(post_resp.status, StatusCode::BAD_REQUEST);
        let body_get = send(&svc, Method::GET, &base, "extra", auth).await;
        assert_eq!(body_get.status, StatusCode::BAD_REQUEST);

        // 3. Invalid/unknown/duplicate query params fail 400.
        for bad_q in [
            "unknown=1",
            "installed=maybe",
            "office_id=../bad",
            "installed=true&installed=false",
        ] {
            let resp = send(&svc, Method::GET, &format!("{base}?{bad_q}"), "", auth).await;
            assert_eq!(resp.status, StatusCode::BAD_REQUEST, "query={bad_q}");
        }

        // 4. Foreign organization and foreign office_id fail closed 404.
        let foreign_org = send(
            &svc,
            Method::GET,
            &format!("/api/v1/organizations/{FOREIGN_ORG_ID}/cli-runtimes"),
            "",
            auth,
        )
        .await;
        assert_eq!(foreign_org.status, StatusCode::NOT_FOUND);

        let foreign_office = send(
            &svc,
            Method::GET,
            &format!("{base}?office_id={FOREIGN_OFFICE_ID}"),
            "",
            auth,
        )
        .await;
        assert_eq!(foreign_office.status, StatusCode::NOT_FOUND);
        assert!(office.take_calls().is_empty());

        // 5. Default call targets HQ office with installed_only=false.
        let hq_resp = send(&svc, Method::GET, &base, "", auth).await;
        assert_eq!(hq_resp.status, StatusCode::OK, "{}", hq_resp.body);
        assert_eq!(hq_resp.body["result"], hq_payload);
        let calls = office.take_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].office_id, HQ_OFFICE_ID);
        assert_eq!(calls[0].method, "provider.cli_runtimes.list");
        assert_eq!(calls[0].params, json!({"installed_only": false}));
        assert!(calls[0].options.retry_on_transport);

        // 6. Explicit office_id + installed=true targets that office and retries on stale grant.
        let sat_resp = send(
            &svc,
            Method::GET,
            &format!("{base}?office_id={SAT_OFFICE_ID}&installed=true"),
            "",
            auth,
        )
        .await;
        assert_eq!(sat_resp.status, StatusCode::OK, "{}", sat_resp.body);
        assert_eq!(sat_resp.body["result"], sat_payload);
        let calls = office.take_calls();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|c| c.office_id == SAT_OFFICE_ID));
        assert!(calls
            .iter()
            .all(|c| c.params == json!({"installed_only": true})));
    });
}

#[test]
fn provider_connection_create_route_rejects_client_ids_and_preserves_error_field() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut invalid_key = ApiError::new(ErrorCode::InvalidName, "key must be a single line");
        invalid_key.field = Some("key".into());
        let mut duplicate_key = ApiError::new(
            ErrorCode::AlreadyExists,
            "a provider connection or model profile with that key already exists",
        );
        duplicate_key.field = Some("key".into());

        let created_payload = json!({
            "connection_id": "0193a5c0-0000-7000-8000-000000000101",
            "default_profile_id": "0193a5c0-0000-7000-8000-000000000102",
            "revision": 1,
            "generation": 4
        });
        let office = Arc::new(FakeOffice::new(vec![
            Ok(created_payload.clone()),
            Err(OfficeFailure::Refused(invalid_key)),
            Err(OfficeFailure::Refused(duplicate_key)),
        ]));
        let svc = build_service(Arc::clone(&office));
        let (cookie, proof) = sign_in(&svc).await;
        let auth = Some((cookie.as_str(), proof.as_str()));
        let path = format!("/api/v1/organizations/{ORG_ID}/provider-connections");
        let cmd = "0193a5c0-0000-7000-8000-000000000201";

        // 1. Client-supplied connection_id or default_profile_id is rejected strictly with 400
        // and never reaches the office.
        for extra in ["connection_id", "default_profile_id"] {
            let body = json!({
                "command_id": cmd,
                extra: "0193a5c0-0000-7000-8000-000000000999",
                "key": "claude-team",
                "name": "Claude Team",
                "provider_type": "anthropic",
                "auth_mode": "subscription_cli",
                "subscription_identity": "team@example.com",
                "runtime_driver": "claude",
                "max_concurrent_turns": 1
            })
            .to_string();
            let resp = send(&svc, Method::POST, &path, &body, auth).await;
            assert_eq!(
                resp.status,
                StatusCode::BAD_REQUEST,
                "{extra}: {}",
                resp.body
            );
            assert_eq!(resp.body["error"]["code"], "invalid_request");
        }
        assert!(office.take_calls().is_empty());

        // 2. Command-id-only create succeeds and returns office-minted connection_id + default_profile_id.
        let valid_body = json!({
            "command_id": cmd,
            "key": "claude-team",
            "name": "Claude Team",
            "provider_type": "anthropic",
            "auth_mode": "subscription_cli",
            "subscription_identity": "team@example.com",
            "runtime_driver": "claude",
            "max_concurrent_turns": 1
        })
        .to_string();
        let ok = send(&svc, Method::POST, &path, &valid_body, auth).await;
        assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
        assert_eq!(ok.body["result"], created_payload);
        let calls = office.take_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].office_id, HQ_OFFICE_ID);
        assert_eq!(calls[0].method, "provider.connection.create");
        assert!(calls[0].params.get("connection_id").is_none());
        assert!(calls[0].params.get("default_profile_id").is_none());

        // 3. Field-attributed office refusals preserve `error.field` on both 400 and 409.
        let bad_name = send(&svc, Method::POST, &path, &valid_body, auth).await;
        assert_eq!(
            bad_name.status,
            StatusCode::BAD_REQUEST,
            "{}",
            bad_name.body
        );
        assert_eq!(bad_name.body["error"]["code"], "invalid_name");
        assert_eq!(bad_name.body["error"]["field"], "key");

        let dup = send(&svc, Method::POST, &path, &valid_body, auth).await;
        assert_eq!(dup.status, StatusCode::CONFLICT, "{}", dup.body);
        assert_eq!(dup.body["error"]["code"], "already_exists");
        assert_eq!(dup.body["error"]["field"], "key");
    });
}

#[test]
fn provider_connection_create_and_update_preserve_field_on_secret_refusal() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let secret_key = "sk-ant-http-secret-key-999";
        let secret_name = "Bearer http-secret-name-999";

        let mut create_refusal = ApiError::new(
            ErrorCode::InvalidName,
            "connection slug looks like a credential or API token; store credentials in the encrypted host vault, not the connection slug",
        );
        create_refusal.field = Some("key".into());

        let mut update_refusal = ApiError::new(
            ErrorCode::InvalidName,
            "value looks like a credential or API token; store credentials in the encrypted host vault, not in connection metadata",
        );
        update_refusal.field = Some("name".into());

        let office = Arc::new(FakeOffice::new(vec![
            Err(OfficeFailure::Refused(create_refusal)),
            Err(OfficeFailure::Refused(update_refusal)),
        ]));
        let svc = build_service(Arc::clone(&office));
        let (cookie, proof) = sign_in(&svc).await;
        let auth = Some((cookie.as_str(), proof.as_str()));

        let create_path = format!("/api/v1/organizations/{ORG_ID}/provider-connections");
        let create_body = json!({
            "command_id": "0193a5c0-0000-7000-8000-000000000301",
            "key": secret_key,
            "name": "Claude Team",
            "provider_type": "anthropic",
            "auth_mode": "api_key",
            "runtime_driver": "claude",
            "max_concurrent_turns": 1
        })
        .to_string();
        let create_resp = send(&svc, Method::POST, &create_path, &create_body, auth).await;
        assert_eq!(
            create_resp.status,
            StatusCode::BAD_REQUEST,
            "{}",
            create_resp.body
        );
        assert_eq!(create_resp.body["error"]["code"], "invalid_name");
        assert_eq!(create_resp.body["error"]["field"], "key");
        assert!(!create_resp.body.to_string().contains(secret_key));

        let update_path = format!("/api/v1/organizations/{ORG_ID}/provider-connections/update");
        let update_body = json!({
            "command_id": "0193a5c0-0000-7000-8000-000000000302",
            "connection_id": "0193a5c0-0000-7000-8000-000000000101",
            "expected_version": 1,
            "name": secret_name
        })
        .to_string();
        let update_resp = send(&svc, Method::POST, &update_path, &update_body, auth).await;
        assert_eq!(
            update_resp.status,
            StatusCode::BAD_REQUEST,
            "{}",
            update_resp.body
        );
        assert_eq!(update_resp.body["error"]["code"], "invalid_name");
        assert_eq!(update_resp.body["error"]["field"], "name");
        assert!(!update_resp.body.to_string().contains(secret_name));
    });
}
