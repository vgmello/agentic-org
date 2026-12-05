//! Zero-Unix-socket conformance tests for [`ControlPlaneTransport`], [`OfficeTransport`],
//! and [`EventBus`] (`TASK-232` AC #3).
//!
//! Every test in this module runs strictly against custom in-memory port doubles — no
//! `UnixStream`, `UnixDatagram`, or `tokio::sync::broadcast::Sender` is created anywhere here.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::{body::Bytes, header, Method, Request, StatusCode};
use org_host_control::listen::{ListenMode, ListenOrigin};
use org_host_control::organization::BrowserAuth;
use org_proto::costs::{CostSubscriptionUsageCollect, CostSubscriptionUsageCollectParams};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::api::SessionApi;
use crate::assets::BuildFiles;
use crate::event_hub::{EventBus, EventRecvError, EventSubscription, HubEvent};
use crate::ingress::RequestAdmission;
use crate::ports::{
    BoxFuture, ControlPayload, ControlPayloadRef, ControlPlaneTransport, Failure,
    OfficeCallOptions, OfficeFailure, OfficeTransport, RawReplyHook, MAX_CONTROL_BYTES,
};
use crate::service::{ApiLimits, WebService};
use crate::session::{cookie::PROOF_HEADER, SessionCache};
use crate::transport::PeerAddress;
use crate::{Hsts, StaticUi};

const ORIGIN: &str = "http://127.0.0.1:8080";
const HOST: &str = "127.0.0.1:8080";
const INSTANCE: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
const ORG_ID: &str = "0193a5c0-0000-7000-8000-000000000001";
const OFFICE_ID: &str = "0193a5c0-0000-7000-8000-000000000002";
const OP_ID: &str = "01a1c554-5200-7000-8000-000000000009";
const PEER: &str = "192.0.2.42:51000";

type ControlHandler = dyn Fn(&str, &Value) -> Result<Value, Failure> + Send + Sync;

/// Pure in-memory [`ControlPlaneTransport`] double — zero sockets, zero threads.
struct InMemoryControlPlane {
    instance: String,
    generation: u64,
    live: AtomicBool,
    calls: Mutex<Vec<(String, Value)>>,
    handler: Arc<ControlHandler>,
}

impl InMemoryControlPlane {
    fn new(
        handler: impl Fn(&str, &Value) -> Result<Value, Failure> + Send + Sync + 'static,
    ) -> Self {
        Self {
            instance: INSTANCE.to_owned(),
            generation: 7,
            live: AtomicBool::new(true),
            calls: Mutex::new(Vec::new()),
            handler: Arc::new(handler),
        }
    }

    fn methods(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(method, _)| method.clone())
            .collect()
    }

    fn dispatch(
        &self,
        method: &'static str,
        params_json: Zeroizing<Vec<u8>>,
        hook: Option<RawReplyHook>,
    ) -> Result<ControlPayload, Failure> {
        if !self.live.load(Ordering::SeqCst) {
            return Err(Failure::Unavailable);
        }
        let params: Value =
            serde_json::from_slice(&params_json).map_err(|_| Failure::Unavailable)?;
        self.calls
            .lock()
            .unwrap()
            .push((method.to_owned(), params.clone()));
        match (self.handler)(method, &params) {
            Ok(result) => {
                let bytes =
                    Zeroizing::new(serde_json::to_vec(&result).map_err(|_| Failure::Unavailable)?);
                if let Some(hook) = hook {
                    hook(&Ok(ControlPayloadRef::Result(&bytes)));
                }
                Ok(ControlPayload::Result(bytes))
            }
            Err(error) => {
                if let Some(hook) = hook {
                    hook(&Err(error.clone()));
                }
                Err(error)
            }
        }
    }
}

impl ControlPlaneTransport for InMemoryControlPlane {
    fn instance(&self) -> &str {
        &self.instance
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    fn live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    fn close(&self) {
        self.live.store(false, Ordering::SeqCst);
    }

    fn call_raw(
        &self,
        method: &'static str,
        params_json: Zeroizing<Vec<u8>>,
        hook: Option<RawReplyHook>,
    ) -> Result<ControlPayload, Failure> {
        self.dispatch(method, params_json, hook)
    }

    fn call_raw_async(
        &self,
        method: &'static str,
        params_json: Zeroizing<Vec<u8>>,
        hook: Option<RawReplyHook>,
    ) -> BoxFuture<'_, Result<ControlPayload, Failure>> {
        let outcome = self.dispatch(method, params_json, hook);
        Box::pin(async move { outcome })
    }
}

type OfficeCallHandler = dyn Fn(&BrowserAuth, &str, &'static str, &Value, OfficeCallOptions) -> Result<Value, OfficeFailure>
    + Send
    + Sync;
type OfficeMutationHandler =
    dyn Fn(&BrowserAuth, &str, &str, &Value) -> Result<Option<Value>, OfficeFailure> + Send + Sync;

/// Pure in-memory [`OfficeTransport`] double — zero Unix channels, zero host fd transfer.
struct InMemoryOfficeTransport {
    recorded_calls: Mutex<Vec<(String, String, OfficeCallOptions)>>,
    recorded_mutations: Mutex<Vec<(String, String, Value)>>,
    call_handler: Arc<OfficeCallHandler>,
    mutation_handler: Arc<OfficeMutationHandler>,
}

impl InMemoryOfficeTransport {
    fn new(
        call_handler: impl Fn(
                &BrowserAuth,
                &str,
                &'static str,
                &Value,
                OfficeCallOptions,
            ) -> Result<Value, OfficeFailure>
            + Send
            + Sync
            + 'static,
        mutation_handler: impl Fn(&BrowserAuth, &str, &str, &Value) -> Result<Option<Value>, OfficeFailure>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        Self {
            recorded_calls: Mutex::new(Vec::new()),
            recorded_mutations: Mutex::new(Vec::new()),
            call_handler: Arc::new(call_handler),
            mutation_handler: Arc::new(mutation_handler),
        }
    }
}

impl OfficeTransport for InMemoryOfficeTransport {
    fn call_raw<'a>(
        &'a self,
        auth: &'a BrowserAuth,
        office_id: &'a str,
        method: &'static str,
        params: Value,
        options: OfficeCallOptions,
    ) -> BoxFuture<'a, Result<Value, OfficeFailure>> {
        self.recorded_calls.lock().unwrap().push((
            office_id.to_owned(),
            method.to_owned(),
            options,
        ));
        let outcome = (self.call_handler)(auth, office_id, method, &params, options);
        Box::pin(async move { outcome })
    }

    fn dispatch_mutation_raw<'a>(
        &'a self,
        auth: &'a BrowserAuth,
        office_id: &'a str,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<Option<Value>, OfficeFailure>> {
        self.recorded_mutations.lock().unwrap().push((
            office_id.to_owned(),
            method.to_owned(),
            params.clone(),
        ));
        let outcome = (self.mutation_handler)(auth, office_id, method, &params);
        Box::pin(async move { outcome })
    }
}

/// Custom [`EventBus`] backed purely by `mpsc` channels (never touches `broadcast::Sender`).
/// Supports deterministic injection of [`EventRecvError::Lagged`] and records published events.
#[derive(Default)]
struct ChannelEventBus {
    subscribers: Mutex<Vec<mpsc::Sender<Result<HubEvent, EventRecvError>>>>,
    published: Mutex<Vec<HubEvent>>,
}

impl ChannelEventBus {
    fn inject_lag(&self, skipped: u64) {
        let mut subs = self.subscribers.lock().unwrap();
        subs.retain(|tx| tx.try_send(Err(EventRecvError::Lagged(skipped))).is_ok());
    }

    fn published_count(&self) -> usize {
        self.published.lock().unwrap().len()
    }
}

impl EventBus for ChannelEventBus {
    fn publish(&self, event: HubEvent) {
        self.published.lock().unwrap().push(event.clone());
        let mut subs = self.subscribers.lock().unwrap();
        subs.retain(|tx| tx.try_send(Ok(event.clone())).is_ok());
    }

    fn subscribe(&self) -> EventSubscription {
        let (tx, rx) = mpsc::channel(64);
        self.subscribers.lock().unwrap().push(tx);
        EventSubscription::from_channel(rx)
    }
}

fn session_record(id: &str) -> Value {
    json!({
        "session_id": id,
        "account": {"id": "A1", "login": "alex"},
        "admin": true,
        "orgs": [{
            "org_id": ORG_ID,
            "employee_id": "0193a5c0-0000-7000-8000-000000000006",
            "office_ids": [OFFICE_ID]
        }],
        "server_time_ms": 1_794_312_000_000u64,
        "idle_expires_at_ms": u64::MAX / 2
    })
}

fn organization_list_result() -> Value {
    json!({
        "creating": [],
        "organizations": [{
            "id": ORG_ID,
            "name": "Acme",
            "slug": "acme",
            "created_at": "2026-11-10T12:00:00.000Z",
            "employee_id": "0193a5c0-0000-7000-8000-000000000006",
            "recovery": "pending",
            "offices": [{
                "id": OFFICE_ID,
                "organization_id": ORG_ID,
                "name": "HQ",
                "role": "hq",
                "host": "This Host",
                "status": "active",
                "endpoint": "/private/office.sock"
            }]
        }]
    })
}

fn build_gateway(
    host: Arc<InMemoryControlPlane>,
    offices: Arc<InMemoryOfficeTransport>,
    events: Arc<ChannelEventBus>,
) -> WebService<SessionApi> {
    let origin = ListenOrigin::parse(ORIGIN).unwrap();
    let files =
        BuildFiles::from_files([("index.html".into(), b"<script>0</script>".to_vec())]).unwrap();
    let api = SessionApi::from_ports(
        host,
        offices,
        events,
        Arc::new(SessionCache::default()),
        &origin,
        ListenMode::HttpLoopback,
        Arc::new(AtomicBool::new(true)),
    );
    WebService::new(
        StaticUi::new(files, origin.clone(), Hsts::Off),
        api,
        ApiLimits::default(),
        RequestAdmission::new(origin),
    )
    .unwrap()
}

fn http_request(
    method: Method,
    uri: &str,
    cookie_and_proof: Option<(&str, &str)>,
    body: Option<Value>,
) -> Request<Full<Bytes>> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", HOST)
        .header("origin", ORIGIN)
        .header("sec-fetch-site", "same-origin");
    if let Some((cookie, proof)) = cookie_and_proof {
        builder = builder
            .header(header::COOKIE, cookie)
            .header(PROOF_HEADER, proof);
    }
    let payload = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Bytes::from(serde_json::to_vec(&value).unwrap())
        }
        None => Bytes::new(),
    };
    let mut req = builder.body(Full::new(payload)).unwrap();
    req.extensions_mut()
        .insert(PeerAddress(PEER.parse::<SocketAddr>().unwrap()));
    req
}

async fn read_json(
    response: hyper::Response<crate::sse::WebBody>,
) -> (StatusCode, Value, Option<String>) {
    let status = response.status();
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::to_owned);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap();
    (status, json, set_cookie)
}

fn make_auth_mutation_office_transport(
    snapshot_attempts: Arc<AtomicUsize>,
) -> Arc<InMemoryOfficeTransport> {
    Arc::new(InMemoryOfficeTransport::new(
        move |_auth, _office_id, method, _params, _opts| match method {
            "org.snapshot" => {
                // First attempt simulates a stale office grant -> triggers session revalidation.
                if snapshot_attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(OfficeFailure::Refused(org_proto::ApiError::new(
                        org_proto::ErrorCode::NotAuthorized,
                        "stale grant",
                    )));
                }
                Ok(json!({
                    "organization": {
                        "id": ORG_ID,
                        "name": "Acme",
                        "slug": "acme",
                        "created_at": "2026-11-10T12:00:00.000Z",
                        "version": 1
                    },
                    "teams": [],
                    "members": [],
                    "position": { "epoch": 1, "seq": 4 }
                }))
            }
            _ => Err(OfficeFailure::Transport),
        },
        |_auth, _office_id, method, _params| {
            assert_eq!(method, "team.create");
            Ok(Some(json!({
                "id": 9,
                "result": {
                    "operation_id": OP_ID,
                    "status": "committed",
                    "position": { "epoch": 1, "seq": 5 },
                    "result": {
                        "team": {
                            "id": "0193a5c0-0000-7000-8000-000000000099",
                            "name": "Core",
                            "parent_team_id": null,
                            "lead_member_id": null,
                            "version": 1
                        }
                    }
                }
            })))
        },
    ))
}

async fn sign_in_credentials(gateway: &crate::service::WebService<SessionApi>) -> (String, String) {
    let (status, body, cookie) = read_json(
        gateway
            .respond(http_request(
                Method::POST,
                "/api/v1/session/sign-in",
                None,
                Some(json!({"login": "alex", "password": "secret-password-value"})),
            ))
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cookie = cookie.expect("sign-in sets session cookie");
    let proof = body["result"]["proof"].as_str().unwrap().to_owned();
    (cookie, proof)
}

#[test]
fn in_memory_ports_drive_auth_snapshot_revalidation_and_org_mutation_without_unix_sockets() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let host = Arc::new(InMemoryControlPlane::new(|method, _params| match method {
            "session.sign_in" | "session.validate" => Ok(session_record("S-inmem")),
            "instance.view" => Ok(json!({
                "name": "studio",
                "status": "service",
                "web_status": "running",
                "administrator": "present",
                "auth_enabled": true
            })),
            "organization.list" => Ok(organization_list_result()),
            _ => Err(Failure::Unavailable),
        }));

        let snapshot_attempts = Arc::new(AtomicUsize::new(0));
        let offices = make_auth_mutation_office_transport(Arc::clone(&snapshot_attempts));
        let events = Arc::new(ChannelEventBus::default());
        let gateway = build_gateway(Arc::clone(&host), Arc::clone(&offices), Arc::clone(&events));

        // 1. Sign in: exercises ControlPlaneTransport::call_raw + reader-thread caching hook.
        let (cookie, proof) = sign_in_credentials(&gateway).await;

        // 2. GET /api/v1/session hits the in-memory session cache seeded by the sign-in hook!
        let (status, body, _) = read_json(
            gateway
                .respond(http_request(
                    Method::GET,
                    "/api/v1/session",
                    Some((&cookie, &proof)),
                    None,
                ))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["account"]["login"], "alex");
        assert_eq!(host.methods(), vec!["session.sign_in"]);

        // 3. GET /api/v1/organizations/{org}/snapshot: stale grant triggers revalidate + retry.
        let (status, body, _) = read_json(
            gateway
                .respond(http_request(
                    Method::GET,
                    &format!("/api/v1/organizations/{ORG_ID}/snapshot"),
                    Some((&cookie, &proof)),
                    None,
                ))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["resume_cursor"], format!("org:{ORG_ID}:1:4"));
        assert_eq!(snapshot_attempts.load(Ordering::SeqCst), 2);
        assert!(
            host.methods().iter().any(|m| m == "session.validate"),
            "stale office grant must trigger host session revalidation: {:?}",
            host.methods()
        );

        // 4. POST /api/v1/organizations/{org}/teams dispatches through OfficeTransport and
        //    publishes HubEvent::OrganizationChanged onto the custom EventBus.
        let (status, body, _) = read_json(
            gateway
                .respond(http_request(
                    Method::POST,
                    &format!("/api/v1/organizations/{ORG_ID}/teams"),
                    Some((&cookie, &proof)),
                    Some(json!({
                        "operation_id": OP_ID,
                        "scope": { "kind": "organization", "instance_id": INSTANCE, "org_id": ORG_ID },
                        "params": {
                            "name": "Core"
                        }
                    })),
                ))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["outcome"], "completed");
        assert_eq!(events.published_count(), 1);
        assert_eq!(offices.recorded_mutations.lock().unwrap().len(), 1);
    });
}

fn sample_sse_poll_batch() -> org_proto::chat::ChatEventsPollResult {
    org_proto::chat::ChatEventsPollResult {
        org_head_seq: 2,
        org_epoch: 1,
        live_head_seq: 3,
        live_incarnation: "inc-a".into(),
        presence_head_seq: 5,
        snapshot_required: false,
        live_lost: false,
        org_changes: Vec::new(),
        messages_received: Vec::new(),
        message_states: vec![org_proto::msg::MessageStateChangedData {
            id: "m-1".into(),
            thread_id: "t-1".into(),
            to_member_id: "e-2".into(),
            state: org_proto::msg::MessageLifecycleState::Read,
            triage_gen: 1,
            snoozed_until: None,
            snooze_after_task: false,
            reason: None,
            expired_waiting_person: false,
            updated_at: "2026-11-27T10:00:00Z".into(),
        }],
        presence_changes: Vec::new(),
        activity_changes: vec![org_proto::sessions::MemberActivityChangedData {
            member_id: "ada".into(),
            phase: Some(org_proto::sessions::ActivityPhase::RunningTool),
            active_tool_name: Some("Bash".into()),
            active_tool_started_at: None,
            supports_steer: true,
            changed_at: "2026-11-27T10:00:00Z".into(),
        }],
        inbox_changes: Vec::new(),
    }
}

async fn next_sse_frame(body: &mut crate::sse::WebBody) -> String {
    let chunk = tokio::time::timeout(Duration::from_secs(3), body.frame())
        .await
        .expect("frame timeout")
        .expect("stream ended unexpectedly")
        .unwrap()
        .into_data()
        .unwrap();
    String::from_utf8(chunk.to_vec()).unwrap()
}

async fn open_three_feed_sse_stream(
    gateway: &crate::service::WebService<SessionApi>,
    cookie: &str,
    proof: &str,
) -> crate::sse::WebBody {
    let response = gateway
        .respond(http_request(
            Method::POST,
            "/api/v1/events/stream",
            Some((cookie, proof)),
            Some(json!({
                "subscriptions": [
                    {
                        "scope": { "kind": "organization", "instance_id": INSTANCE, "org_id": ORG_ID },
                        "feed": "organization"
                    },
                    {
                        "scope": { "kind": "organization", "instance_id": INSTANCE, "org_id": ORG_ID },
                        "feed": "messaging"
                    },
                    {
                        "scope": { "kind": "organization", "instance_id": INSTANCE, "org_id": ORG_ID },
                        "feed": "presence"
                    }
                ]
            })),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    response.into_body()
}

#[test]
fn in_memory_event_bus_and_office_transport_drive_sse_push_lag_resync_and_revocation() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let host = Arc::new(InMemoryControlPlane::new(|method, _params| match method {
            "session.sign_in" | "session.validate" => Ok(session_record("S-sse-1")),
            "organization.list" => Ok(organization_list_result()),
            _ => Err(Failure::Unavailable),
        }));
        let polls = Arc::new(Mutex::new(VecDeque::from([
            Ok(serde_json::to_value(sample_sse_poll_batch()).unwrap()),
            Err(OfficeFailure::Refused(org_proto::ApiError::new(
                org_proto::ErrorCode::NotAuthorized,
                "stop polling after bootstrap batch",
            ))),
        ])));
        let seen_wait_ms = Arc::new(Mutex::new(Vec::<Option<u64>>::new()));
        let poll_queue = Arc::clone(&polls);
        let wait_log = Arc::clone(&seen_wait_ms);
        let offices = Arc::new(InMemoryOfficeTransport::new(
            move |_auth, _office_id, method, params, _opts| {
                assert_eq!(method, "chat.events_poll");
                wait_log
                    .lock()
                    .unwrap()
                    .push(params.get("wait_ms").and_then(Value::as_u64));
                poll_queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(Err(OfficeFailure::Transport))
            },
            |_auth, _office_id, _method, _params| Ok(None),
        ));
        let events = Arc::new(ChannelEventBus::default());
        let gateway = build_gateway(Arc::clone(&host), Arc::clone(&offices), Arc::clone(&events));
        let (cookie, proof) = sign_in_credentials(&gateway).await;
        let mut stream = open_three_feed_sse_stream(&gateway, &cookie, &proof).await;

        assert!(next_sse_frame(&mut stream)
            .await
            .contains("\"type\":\"ready\""));
        let bootstrap = next_sse_frame(&mut stream).await;
        assert!(bootstrap.contains("\"type\":\"resync\""), "{bootstrap}");
        assert!(
            bootstrap.contains("\"reason\":\"snapshot_required\""),
            "{bootstrap}"
        );
        assert!(
            bootstrap.contains("\"feed\":\"organization\""),
            "{bootstrap}"
        );
        assert!(!bootstrap.contains("\"data\""), "{bootstrap}");
        assert!(next_sse_frame(&mut stream)
            .await
            .contains("\"message.state_changed\""));
        assert!(next_sse_frame(&mut stream)
            .await
            .contains("\"member.activity_changed\""));

        // Verify TASK-140 push-poll cadence: first poll immediate (None), second long-wait (10_000).
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(*seen_wait_ms.lock().unwrap(), vec![None, Some(10_000)]);

        // Publish a live org change on the custom EventBus (zero broadcast::Sender involved).
        events.publish(HubEvent::OrganizationChanged {
            org_id: ORG_ID.to_owned(),
            cursor: format!("org:{ORG_ID}:1:9"),
            event: "team.created".to_owned(),
            data: json!({ "operation_id": OP_ID }),
        });
        assert!(next_sse_frame(&mut stream)
            .await
            .contains("\"team.created\""));

        // Deterministically trigger slow-subscriber lag -> resync(slow_consumer) for all 3 feeds.
        events.inject_lag(12);
        let mut resync_feeds = Vec::new();
        for _ in 0..3 {
            let frame = next_sse_frame(&mut stream).await;
            assert!(frame.contains("\"type\":\"resync\""), "{frame}");
            assert!(frame.contains("\"slow_consumer\""), "{frame}");
            resync_feeds.push(frame);
        }
        assert!(resync_feeds.iter().any(|f| f.contains("\"organization\"")));
        assert!(resync_feeds.iter().any(|f| f.contains("\"messaging\"")));
        assert!(resync_feeds.iter().any(|f| f.contains("\"presence\"")));

        // Session revocation emits session_ended and closes the stream gracefully.
        events.publish(HubEvent::SessionEnded {
            session_id: "S-sse-1".to_owned(),
        });
        assert!(next_sse_frame(&mut stream)
            .await
            .contains("\"type\":\"session_ended\""));
        assert!(
            tokio::time::timeout(Duration::from_secs(2), stream.frame())
                .await
                .unwrap()
                .is_none(),
            "revoked SSE stream must close cleanly"
        );
    });
}

#[test]
fn control_plane_and_office_ports_enforce_bounds_desync_close_and_isolated_options() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        // 1. Mismatched wire reply id closes the ControlPlaneTransport.
        struct DesyncHost(AtomicBool);
        impl ControlPlaneTransport for DesyncHost {
            fn instance(&self) -> &str {
                INSTANCE
            }
            fn generation(&self) -> u64 {
                1
            }
            fn live(&self) -> bool {
                self.0.load(Ordering::SeqCst)
            }
            fn close(&self) {
                self.0.store(false, Ordering::SeqCst);
            }
            fn call_raw(
                &self,
                _method: &'static str,
                _params_json: Zeroizing<Vec<u8>>,
                _hook: Option<RawReplyHook>,
            ) -> Result<ControlPayload, Failure> {
                Ok(ControlPayload::Frame {
                    id: 1,
                    bytes: Zeroizing::new(br#"{"id":99,"result":{}}"#.to_vec()),
                })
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
        let desync: Arc<dyn ControlPlaneTransport> = Arc::new(DesyncHost(AtomicBool::new(true)));
        assert!(desync.live());
        assert_eq!(
            desync.request::<org_host_control::ops::WebServing>(&Default::default()),
            Err(Failure::Unavailable)
        );
        assert!(
            !desync.live(),
            "reply id mismatch must close the ControlPlaneTransport"
        );

        // 2. Oversized control params are rejected before touching the transport.
        let oversized = "x".repeat(MAX_CONTROL_BYTES);
        assert_eq!(
            super::encode_control_params(&oversized).err(),
            Some(Failure::Unavailable)
        );

        // 3. OfficeTransport::call_typed_isolated forwards OfficeCallOptions::isolated().
        let office = Arc::new(InMemoryOfficeTransport::new(
            |_auth, _office_id, method, _params, opts| {
                assert_eq!(method, "cost.subscription_usage.collect");
                assert!(opts.isolated);
                assert!(!opts.retry_on_transport);
                Ok(json!({
                    "snapshots": [],
                    "collected_at": "2026-11-27T10:00:00Z"
                }))
            },
            |_auth, _office_id, _method, _params| Ok(None),
        ));
        let port: Arc<dyn OfficeTransport> = office.clone();
        let auth = BrowserAuth::local_authless(org_host_control::browser::BrowserOrigin {
            scheme: "http".into(),
            host: "127.0.0.1".into(),
            port: 8080,
        });
        let result = port
            .call_typed_isolated::<CostSubscriptionUsageCollect>(
                &auth,
                OFFICE_ID,
                &CostSubscriptionUsageCollectParams::default(),
            )
            .await
            .unwrap();
        assert!(result.snapshots.is_empty());
        assert_eq!(office.recorded_calls.lock().unwrap().len(), 1);
    });
}

/// A messaging cursor from an earlier office start is lost: the subscriber gets a messaging
/// resync, and the batch counted from the new start is not delivered as if it followed it.
#[test]
fn a_messaging_cursor_from_another_office_start_gets_a_resync() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let host = Arc::new(InMemoryControlPlane::new(|method, _params| match method {
            "session.sign_in" | "session.validate" => Ok(session_record("S-sse-1")),
            "organization.list" => Ok(organization_list_result()),
            _ => Err(Failure::Unavailable),
        }));
        let polls = Arc::new(Mutex::new(VecDeque::from([Ok(serde_json::to_value(
            sample_sse_poll_batch(),
        )
        .unwrap())])));
        let offices = Arc::new(InMemoryOfficeTransport::new(
            move |_auth, _office_id, _method, _params, _opts| {
                polls.lock().unwrap().pop_front().unwrap_or_else(|| {
                    Err(OfficeFailure::Refused(org_proto::ApiError::new(
                        org_proto::ErrorCode::NotAuthorized,
                        "stop polling",
                    )))
                })
            },
            |_auth, _office_id, _method, _params| Ok(None),
        ));
        let gateway = build_gateway(host, offices, Arc::new(ChannelEventBus::default()));
        let (cookie, proof) = sign_in_credentials(&gateway).await;
        let scope = json!({ "kind": "organization", "instance_id": INSTANCE, "org_id": ORG_ID });
        let response = gateway
            .respond(http_request(
                Method::POST,
                "/api/v1/events/stream",
                Some((&cookie, &proof)),
                Some(json!({ "subscriptions": [
                    { "scope": scope, "feed": "organization", "cursor": format!("org:{ORG_ID}:1:2") },
                    { "scope": scope, "feed": "messaging", "cursor": format!("msg:{ORG_ID}:inc-old:1") },
                ]})),
            ))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = response.into_body();
        assert!(next_sse_frame(&mut stream)
            .await
            .contains("\"type\":\"ready\""));
        let resync = next_sse_frame(&mut stream).await;
        assert!(resync.contains("\"type\":\"resync\""), "{resync}");
        assert!(resync.contains("\"feed\":\"messaging\""), "{resync}");
        // The stale batch's state change is dropped; the stream then ends on the refusal.
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(Duration::from_millis(300), stream.frame()).await
        {
            let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
            assert!(!text.contains("message.state_changed"), "{text}");
        }
    });
}

/// Opens an organization-feed stream from `cursor` over one office poll batch, then returns
/// every frame until the stream ends on the office's refusal.
async fn org_feed_frames(
    cursor: String,
    batch: org_proto::chat::ChatEventsPollResult,
) -> Vec<String> {
    let host = Arc::new(InMemoryControlPlane::new(|method, _params| match method {
        "session.sign_in" | "session.validate" => Ok(session_record("S-sse-1")),
        "organization.list" => Ok(organization_list_result()),
        _ => Err(Failure::Unavailable),
    }));
    let polls = Arc::new(Mutex::new(VecDeque::from([Ok(serde_json::to_value(
        batch,
    )
    .unwrap())])));
    let offices = Arc::new(InMemoryOfficeTransport::new(
        move |_auth, _office_id, _method, _params, _opts| {
            polls.lock().unwrap().pop_front().unwrap_or_else(|| {
                Err(OfficeFailure::Refused(org_proto::ApiError::new(
                    org_proto::ErrorCode::NotAuthorized,
                    "stop polling",
                )))
            })
        },
        |_auth, _office_id, _method, _params| Ok(None),
    ));
    let gateway = build_gateway(host, offices, Arc::new(ChannelEventBus::default()));
    let (cookie, proof) = sign_in_credentials(&gateway).await;
    let scope = json!({ "kind": "organization", "instance_id": INSTANCE, "org_id": ORG_ID });
    let response = gateway
        .respond(http_request(
            Method::POST,
            "/api/v1/events/stream",
            Some((&cookie, &proof)),
            Some(json!({ "subscriptions": [
                { "scope": scope, "feed": "organization", "cursor": cursor },
            ]})),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body();
    let mut frames = Vec::new();
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_millis(300), stream.frame()).await
    {
        frames.push(String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap());
    }
    frames
}

/// An inbox hint on the organization feed carries the organization log cursor it follows.
#[test]
fn inbox_changed_frames_carry_the_organization_cursor() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut batch = sample_sse_poll_batch();
        batch.inbox_changes = vec![org_proto::inbox::InboxChangedData {
            counts: Default::default(),
            as_of: org_proto::inbox::InboxPosition {
                epoch: "instance".into(),
                seq: 40,
            },
            degraded: Vec::new(),
        }];
        let frames = org_feed_frames(format!("org:{ORG_ID}:1:2"), batch).await;
        let inbox = frames
            .iter()
            .find(|f| f.contains("\"inbox.changed\""))
            .expect("an inbox.changed frame");
        assert!(
            inbox.contains(&format!("\"cursor\":\"org:{ORG_ID}:1:2\"")),
            "{inbox}"
        );
    });
}

/// An organization cursor from another epoch counts a different log: the subscriber reloads.
#[test]
fn an_organization_cursor_from_another_epoch_gets_a_resync() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let frames = org_feed_frames(format!("org:{ORG_ID}:7:2"), sample_sse_poll_batch()).await;
        assert!(
            frames.iter().any(|f| f.contains("\"type\":\"resync\"")
                && f.contains("\"feed\":\"organization\"")
                && f.contains("\"snapshot_required\"")),
            "{frames:?}"
        );
    });
}

/// `TASK-333.51`: `GET /organizations/{org}/presence` relays the office's `who` cards; a
/// refused office grant stays a refusal, and no session is a 401.
#[test]
fn presence_route_relays_who_and_keeps_office_refusals() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let host = Arc::new(InMemoryControlPlane::new(|method, _params| match method {
            "session.sign_in" | "session.validate" => Ok(session_record("S-presence")),
            "organization.list" => Ok(organization_list_result()),
            _ => Err(Failure::Unavailable),
        }));
        let refuse = Arc::new(AtomicBool::new(false));
        let refuse_office = Arc::clone(&refuse);
        let offices = Arc::new(InMemoryOfficeTransport::new(
            move |_auth, _office_id, method, params, _opts| {
                assert_eq!((method, params), ("who", &json!({})));
                if refuse_office.load(Ordering::SeqCst) {
                    return Err(OfficeFailure::Refused(org_proto::ApiError::new(
                        org_proto::ErrorCode::NotAuthorized,
                        "not a member",
                    )));
                }
                Ok(json!({"members": [{
                    "id": "01M6W", "name": "Agy", "kind": "agent", "teams": [],
                    "presence": "needs_you", "revision": 1,
                    "session_mode": "external", "external_session": {
                        "connected_office_id": "hq", "connected_office_name": "HQ",
                        "lease_state": "active", "lease_expires_at": "2026-12-05T00:00:00.000Z"
                    }
                }]}))
            },
            |_, _, _, _| Ok(None),
        ));
        let gateway = build_gateway(host, offices, Arc::new(ChannelEventBus::default()));
        let target = format!("/api/v1/organizations/{ORG_ID}/presence");

        let (status, _, _) = read_json(
            gateway
                .respond(http_request(Method::GET, &target, None, None))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let (cookie, proof) = sign_in_credentials(&gateway).await;
        let get = || http_request(Method::GET, &target, Some((&cookie, &proof)), None);
        let (status, body, _) = read_json(gateway.respond(get()).await).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["members"][0]["presence"], "needs_you");
        assert_eq!(body["result"]["members"][0]["session_mode"], "external");
        assert_eq!(
            body["result"]["members"][0]["external_session"]["lease_state"],
            "active"
        );

        refuse.store(true, Ordering::SeqCst);
        let (status, body, _) = read_json(gateway.respond(get()).await).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    });
}

#[test]
fn cli_transport_preserves_session_identity_and_permission_denial_on_office_calls() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let pair = Arc::new(Mutex::new(None::<(Value, Value)>));
        let revoked = Arc::new(AtomicBool::new(false));
        let host_pair = pair.clone();
        let host_revoked = revoked.clone();
        let host = Arc::new(InMemoryControlPlane::new(move |method, params| {
            let mut session = session_record("S-cli");
            session["admin"] = json!(false);
            match method {
                "session.sign_in" => {
                    *host_pair.lock().unwrap() = Some((
                        params["cookie_digest"].clone(),
                        params["proof_digest"].clone(),
                    ));
                    Ok(session)
                }
                "session.validate" if !host_revoked.load(Ordering::SeqCst) => Ok(session),
                "session.validate" => Err(Failure::Denied),
                _ => Err(Failure::Unavailable),
            }
        }));
        let office_revoked = revoked.clone();
        let offices = Arc::new(InMemoryOfficeTransport::new(
            move |auth, office, method, _params, options| {
                assert_eq!(office, OFFICE_ID);
                assert!(!auth.local_authless);
                assert!(!options.retry_on_transport);
                let (cookie, proof) = pair.lock().unwrap().clone().unwrap();
                assert_eq!(serde_json::to_value(auth.cookie_digest).unwrap(), cookie);
                assert_eq!(serde_json::to_value(auth.proof_digest).unwrap(), proof);
                if office_revoked.load(Ordering::SeqCst) {
                    return Err(OfficeFailure::BeforeDispatch(Failure::Denied));
                }
                if method == "who" {
                    return Ok(json!({"members": []}));
                }
                Err(OfficeFailure::Refused(org_proto::ApiError::new(
                    org_proto::ErrorCode::NotAuthorized,
                    "Owner permission required",
                )))
            },
            |_, _, _, _| panic!("unexpected mutation bypass"),
        ));
        let gateway = build_gateway(host, offices.clone(), Arc::new(ChannelEventBus::default()));
        let (cookie, proof) = sign_in_credentials(&gateway).await;
        let send = |method, params| {
            http_request(
                Method::POST,
                "/api/v1/cli/command",
                Some((&cookie, &proof)),
                Some(
                    json!({"org_id":ORG_ID,"office_id":OFFICE_ID,"method":method,"params":params}),
                ),
            )
        };
        let (status, _, _) = read_json(gateway.respond(send("who", json!({}))).await).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = read_json(
            gateway
                .respond(send(
                    "team.create",
                    json!({"name":"New","command_id":"00000000000000000000000001"}),
                ))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        revoked.store(true, Ordering::SeqCst);
        let (status, body, _) = read_json(gateway.respond(send("who", json!({}))).await).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["error"]["code"], "not_authorized");
    });
}

/// `TASK-333.26`: `POST /tasks` must NEVER answer HTTP 503 when the write was dispatched and its
/// outcome is unknown (transport drop/timeout or ambiguous office error like `timeout`,
/// `storage_error`, or `unknown`). It must return HTTP 504 `unknown` with `operation_id` so an
/// idempotent retry with the same `command_id` returns the original committed task without
/// duplicating it; only genuine pre-dispatch failures return 503.
#[test]
fn post_tasks_returns_504_on_post_dispatch_unknown_and_idempotent_retry_returns_created_task() {
    use std::collections::BTreeMap;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let host = Arc::new(InMemoryControlPlane::new(|method, _params| match method {
            "session.sign_in" | "session.validate" => Ok(session_record("S-tasks-504")),
            "organization.list" => Ok(organization_list_result()),
            _ => Err(Failure::Unavailable),
        }));

        #[derive(Clone)]
        enum Mode {
            CommitThenDropReply,
            Normal,
            Refuse(org_proto::ErrorCode),
            BeforeDispatchUnavailable,
        }

        let mode = Arc::new(Mutex::new(Mode::CommitThenDropReply));
        let committed: Arc<Mutex<BTreeMap<String, Value>>> = Arc::new(Mutex::new(BTreeMap::new()));
        let mode_office = Arc::clone(&mode);
        let committed_office = Arc::clone(&committed);

        let mock_task = |task_id: &str, number: u64, params: &Value| {
            json!({
                "id": task_id,
                "office_code": "A",
                "number": number,
                "key": format!("T-A{number}"),
                "revision": 1,
                "team_id": params["team_id"],
                "type": "task",
                "title": params["title"],
                "status": "todo",
                "priority": "normal",
                "created_by_kind": "employee",
                "updated_by_kind": "employee",
                "checklist_total": 0,
                "checklist_done": 0,
                "comment_count": 0,
                "watcher_count": 0
            })
        };

        let offices = Arc::new(InMemoryOfficeTransport::new(
            move |_auth, _office_id, method, params, options| {
                assert_eq!(method, "tasks.create");
                assert!(!options.retry_on_transport, "writes must never auto-retry");
                let cmd_id = params["command_id"].as_str().unwrap().to_owned();
                let task_id = params["task_id"].as_str().unwrap().to_owned();
                let current = mode_office.lock().unwrap().clone();
                match current {
                    Mode::BeforeDispatchUnavailable => {
                        Err(OfficeFailure::BeforeDispatch(Failure::Unavailable))
                    }
                    Mode::Refuse(code) => Err(OfficeFailure::Refused(org_proto::ApiError::new(
                        code,
                        "office error after dispatch",
                    ))),
                    Mode::CommitThenDropReply => {
                        let mut ledger = committed_office.lock().unwrap();
                        let number = (ledger.len() + 1) as u64;
                        ledger
                            .entry(cmd_id)
                            .or_insert_with(|| mock_task(&task_id, number, params));
                        // Simulate reply timeout / socket drop AFTER durable commit.
                        Err(OfficeFailure::Transport)
                    }
                    Mode::Normal => {
                        let mut ledger = committed_office.lock().unwrap();
                        if let Some(existing) = ledger.get(&cmd_id) {
                            return Ok(json!({ "task": existing.clone() }));
                        }
                        let number = (ledger.len() + 1) as u64;
                        let task = mock_task(&task_id, number, params);
                        ledger.insert(cmd_id, task.clone());
                        Ok(json!({ "task": task }))
                    }
                }
            },
            |_, _, _, _| Ok(None),
        ));

        let gateway = build_gateway(host, offices, Arc::new(ChannelEventBus::default()));
        let (cookie, proof) = sign_in_credentials(&gateway).await;
        let path = format!("/api/v1/organizations/{ORG_ID}/tasks");
        let cmd_id = "0193a5c0-0000-7000-8000-000000000790";
        let task_id = "0193a5c0-0000-7000-8000-000000000791";
        let create_body = json!({
            "command_id": cmd_id,
            "task_id": task_id,
            "team_id": "0193a5c0-0000-7000-8000-000000000010",
            "title": "Committed task with dropped reply",
            "body_markdown": ""
        });

        // 1. Committed write whose transport reply drops/times out -> 504 unknown (NEVER 503).
        let (status, body, _) = read_json(
            gateway
                .respond(http_request(
                    Method::POST,
                    &path,
                    Some((&cookie, &proof)),
                    Some(create_body.clone()),
                ))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
        assert_eq!(body["outcome"], "unknown");
        assert_eq!(body["operation_id"], cmd_id);
        assert_eq!(committed.lock().unwrap().len(), 1);

        // 2. Idempotent retry with the same command_id returns 200 with the original task.
        *mode.lock().unwrap() = Mode::Normal;
        let (status, body, _) = read_json(
            gateway
                .respond(http_request(
                    Method::POST,
                    &path,
                    Some((&cookie, &proof)),
                    Some(create_body.clone()),
                ))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["task"]["id"], task_id);
        assert_eq!(body["result"]["task"]["key"], "T-A1");
        assert_eq!(
            committed.lock().unwrap().len(),
            1,
            "idempotent retry must not create a duplicate task"
        );

        // 3. Ambiguous post-dispatch office errors (timeout, storage_error, unknown) -> 504, never 503.
        for code in [
            org_proto::ErrorCode::Timeout,
            org_proto::ErrorCode::StorageError,
            org_proto::ErrorCode::Unknown,
        ] {
            *mode.lock().unwrap() = Mode::Refuse(code);
            let (status, body, _) = read_json(
                gateway
                    .respond(http_request(
                        Method::POST,
                        &path,
                        Some((&cookie, &proof)),
                        Some(create_body.clone()),
                    ))
                    .await,
            )
            .await;
            assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{code:?}: {body}");
            assert_eq!(body["outcome"], "unknown", "{code:?}");
            assert_eq!(body["operation_id"], cmd_id, "{code:?}");
        }

        // 4. Genuine pre-dispatch failure still returns 503.
        *mode.lock().unwrap() = Mode::BeforeDispatchUnavailable;
        let (status, body, _) = read_json(
            gateway
                .respond(http_request(
                    Method::POST,
                    &path,
                    Some((&cookie, &proof)),
                    Some(create_body.clone()),
                ))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");

        // 5. Definite permanent refusal keeps its exact HTTP class (409 conflict).
        *mode.lock().unwrap() = Mode::Refuse(org_proto::ErrorCode::OperationReused);
        let (status, body, _) = read_json(
            gateway
                .respond(http_request(
                    Method::POST,
                    &path,
                    Some((&cookie, &proof)),
                    Some(create_body),
                ))
                .await,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["code"], "operation_reused");
    });
}
