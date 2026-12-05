use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use org_github::testkit::FakeGitHubHttpClient;
use org_github::{
    GitHubError, GitHubHttpClient, GitHubHttpRequest, GitHubHttpResponse, HttpMethod,
};
use org_office::{Office, TestOffice, TestSatellite};
use org_proto::github::{
    GitHubConnectionError, GitHubConnectionState, GITHUB_APPLICATIONS_SETTINGS_URL,
};
use org_proto::org::{MemberAddPersonParams, TeamCreateParams};
use org_proto::ErrorCode;

use super::vault::{self, agent_vault_dir, agent_vault_path};
use super::{Clock, GitHubService};

struct FakeClock {
    state: Mutex<(Instant, u64)>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            state: Mutex::new((Instant::now(), 1_770_000_000_000)),
        }
    }

    fn advance(&self, delta: Duration) {
        let mut guard = self.state.lock().unwrap();
        guard.0 += delta;
        guard.1 = guard.1.saturating_add(delta.as_millis() as u64);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.state.lock().unwrap().0
    }

    fn now_epoch_ms(&self) -> u64 {
        self.state.lock().unwrap().1
    }
}

fn uuid(n: u64) -> String {
    format!("018bce83-1350-7000-8000-{n:012x}")
}

fn make_hq_with_member() -> (Arc<Office>, String, String) {
    let office = Arc::new(Office::for_test(TestOffice::default()));
    org_platform::fs::set_owner_only_dir(office.folder()).unwrap();
    let owner = office.owner_member_id().to_owned();
    let root_team = office.org_snapshot().unwrap().teams[0].id.clone();
    let team_id = office
        .submit_org(
            &owner,
            org_office::rules::OrgCommand::TeamCreate(TeamCreateParams {
                command_id: uuid(10),
                slug: None,
                name: "Eng".into(),
                owner_team_id: Some(root_team),
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let member = office
        .submit_org(
            &owner,
            org_office::rules::OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: uuid(11),
                name: "Alice Member".into(),
                handle: Some("alice".into()),
                home_team_id: Some(team_id),
                contact: None,
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    (office, owner, member)
}

#[test]
fn vault_round_trip_and_refuses_aad_mismatch_symlink_wrong_mode_and_wrong_version() {
    let office = Arc::new(Office::for_test(TestOffice::default()));
    org_platform::fs::set_owner_only_dir(office.folder()).unwrap();

    let token = "test_vault_roundtrip_value";
    vault::store_agent_token(
        &office,
        "acme-agents",
        98765,
        "2026-12-05T10:00:00.000Z",
        token,
    )
    .unwrap();

    let path = agent_vault_path(&office);
    let dir = agent_vault_dir(&office);
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );

    // Persisted JSON has exact expected fields and never stores plaintext token.
    let raw_text = std::fs::read_to_string(&path).unwrap();
    assert!(!raw_text.contains(token));
    let raw_json: serde_json::Value = serde_json::from_str(&raw_text).unwrap();
    assert_eq!(raw_json["version"], 1);
    assert_eq!(raw_json["organization_id"], office.info().org_id);
    assert_eq!(raw_json["office_id"], office.info().office_id);
    assert_eq!(raw_json["login"], "acme-agents");
    assert_eq!(raw_json["github_user_id"], 98765);
    assert_eq!(raw_json["connected_at"], "2026-12-05T10:00:00.000Z");
    assert!(raw_json["wrapped_token_b64"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));

    let meta = vault::load_agent_metadata(&office).unwrap().unwrap();
    assert_eq!(meta.login, "acme-agents");
    assert_eq!(meta.github_user_id, 98765);
    let loaded = vault::load_agent_token(&office).unwrap().unwrap();
    assert_eq!(loaded.as_str(), token);

    // Wrong file mode (0644) is refused.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        vault::load_agent_token(&office).unwrap_err().code,
        ErrorCode::StorageError
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    // Wrong version (exact-match v1 only; no legacy floor) is refused.
    for bad_ver in [0_u32, 2_u32] {
        let mut tampered = raw_json.clone();
        tampered["version"] = serde_json::json!(bad_ver);
        std::fs::write(&path, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert_eq!(
            vault::load_agent_token(&office).unwrap_err().code,
            ErrorCode::StorageError
        );
    }

    // Tampered AAD binding (organization_id / ciphertext under different binding) is refused.
    let mut bad_org = raw_json.clone();
    bad_org["organization_id"] = serde_json::json!("01950000-0000-7000-8000-000000000999");
    std::fs::write(&path, serde_json::to_vec(&bad_org).unwrap()).unwrap();
    assert_eq!(
        vault::load_agent_token(&office).unwrap_err().code,
        ErrorCode::StorageError
    );

    // Tampered ciphertext fails AEAD authentication.
    let mut bad_ct = raw_json.clone();
    let other_key = org_pki::wrap::derive_wrapping_key(
        office.secrets_key().unwrap().expose_bytes(),
        org_pki::wrap::KeyClass::CodeHostCredential,
    )
    .unwrap();
    let wrong_binding_ct = org_pki::wrap::wrap_code_host_credential(
        &other_key,
        &org_pki::wrap::CodeHostCredentialBinding {
            organization_id: &office.info().org_id,
            office_id: &office.info().office_id,
            account: "member:someone-else",
        },
        token.as_bytes(),
    )
    .unwrap();
    bad_ct["wrapped_token_b64"] = serde_json::json!(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        wrong_binding_ct
    ));
    std::fs::write(&path, serde_json::to_vec(&bad_ct).unwrap()).unwrap();
    assert_eq!(
        vault::load_agent_token(&office).unwrap_err().code,
        ErrorCode::StorageError
    );

    // Symlink at agent.json is refused on both read and delete.
    let decoy = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(decoy.path(), &raw_text).unwrap();
    std::fs::remove_file(&path).unwrap();
    org_platform::fs::create_symlink(decoy.path(), &path).unwrap();
    assert_eq!(
        vault::load_agent_token(&office).unwrap_err().code,
        ErrorCode::StorageError
    );
    assert_eq!(
        vault::delete_agent_token(&office).unwrap_err().code,
        ErrorCode::StorageError
    );
    std::fs::remove_file(&path).unwrap();

    // Re-store cleanly and verify delete removes the file.
    vault::store_agent_token(
        &office,
        "acme-agents",
        98765,
        "2026-12-05T10:00:00.000Z",
        token,
    )
    .unwrap();
    vault::delete_agent_token(&office).unwrap();
    assert!(!path.exists());
    assert!(vault::load_agent_token(&office).unwrap().is_none());
}

#[test]
fn connect_status_interval_slow_down_initiator_visibility_and_disconnect() {
    let (office, owner, member) = make_hq_with_member();
    let fake = Arc::new(FakeGitHubHttpClient::new());
    let clock = Arc::new(FakeClock::new());
    let changes = Arc::new(AtomicUsize::new(0));
    let changes_cb = Arc::clone(&changes);

    fake.on_json(
        HttpMethod::Post,
        "https://github.com/login/device/code",
        200,
        r#"{
            "device_code": "dc_flow_1",
            "user_code": "WXYZ-9876",
            "verification_uri": "https://github.com/login/device",
            "expires_in": 900,
            "interval": 5
        }"#,
    );
    fake.on_sequence(
        HttpMethod::Post,
        "https://github.com/login/oauth/access_token",
        vec![
            Ok(GitHubHttpResponse::new(
                200,
                br#"{"error":"authorization_pending"}"#.to_vec(),
            )),
            Ok(GitHubHttpResponse::new(
                200,
                br#"{"error":"slow_down","interval":11}"#.to_vec(),
            )),
            Ok(GitHubHttpResponse::new(
                200,
                br#"{"access_token":"ghu_connected_agent_tok","token_type":"bearer"}"#.to_vec(),
            )),
        ],
    );
    fake.on_json(
        HttpMethod::Get,
        "https://api.github.com/user",
        200,
        r#"{"login":"acme-agents","id":777}"#,
    );

    let svc = GitHubService::with_http_client(Arc::clone(&office), Arc::clone(&fake) as _)
        .with_clock(Arc::clone(&clock) as _)
        .with_on_change(Arc::new(move || {
            changes_cb.fetch_add(1, Ordering::AcqRel);
        }));

    let initial = svc.status(&member).unwrap();
    assert_eq!(initial.state, GitHubConnectionState::Disconnected);
    assert_eq!(svc.change_counter(), 1);

    // Non-owner cannot start or disconnect.
    assert_eq!(
        svc.start(&member).unwrap_err().code,
        ErrorCode::NotAuthorized
    );
    assert_eq!(
        svc.disconnect(&member).unwrap_err().code,
        ErrorCode::NotAuthorized
    );

    // Owner starts flow.
    let started = svc.start(&owner).unwrap();
    assert_eq!(started.user_code, "WXYZ-9876");
    assert_eq!(started.interval_secs, 5);
    assert_eq!(fake.calls().len(), 1);

    // Status before interval does NOT poll GitHub. Initiator sees pending code; other person does not.
    let owner_view = svc.status(&owner).unwrap();
    assert_eq!(owner_view.state, GitHubConnectionState::Pending);
    assert_eq!(
        owner_view.pending.as_ref().map(|p| p.user_code.as_str()),
        Some("WXYZ-9876")
    );
    let member_view = svc.status(&member).unwrap();
    assert_eq!(member_view.state, GitHubConnectionState::Pending);
    assert!(
        member_view.pending.is_none(),
        "pending code must be visible only to the initiator"
    );
    assert_eq!(fake.calls().len(), 1);

    // Advance 5s -> authorization_pending poll happens.
    clock.advance(Duration::from_secs(5));
    assert_eq!(
        svc.status(&owner).unwrap().state,
        GitHubConnectionState::Pending
    );
    assert_eq!(fake.calls().len(), 2);

    // Advance 5s -> slow_down sets interval to 11s.
    clock.advance(Duration::from_secs(5));
    assert_eq!(
        svc.status(&owner).unwrap().state,
        GitHubConnectionState::Pending
    );
    assert_eq!(fake.calls().len(), 3);

    // Advance only 10s -> still before 11s slow_down interval, so no GitHub poll.
    clock.advance(Duration::from_secs(10));
    assert_eq!(
        svc.status(&owner).unwrap().state,
        GitHubConnectionState::Pending
    );
    assert_eq!(fake.calls().len(), 3);

    // Advance 1s more -> poll gets token + /user -> Connected.
    clock.advance(Duration::from_secs(1));
    let connected = svc.status(&member).unwrap();
    assert_eq!(connected.state, GitHubConnectionState::Connected);
    assert_eq!(connected.login.as_deref(), Some("acme-agents"));
    assert!(connected.connected_at.is_some());
    assert!(connected.pending.is_none());
    assert_eq!(svc.change_counter(), 2);
    assert_eq!(changes.load(Ordering::Acquire), 1);
    assert_eq!(
        svc.agent_token().unwrap().unwrap().as_str(),
        "ghu_connected_agent_tok"
    );

    // Disconnect deletes the vault record and returns revocation guidance.
    let disconnected = svc.disconnect(&owner).unwrap();
    assert_eq!(
        disconnected.account.state,
        GitHubConnectionState::Disconnected
    );
    assert!(disconnected
        .revoke_note
        .contains(GITHUB_APPLICATIONS_SETTINGS_URL));
    assert!(!agent_vault_path(&office).exists());
    assert!(svc.agent_token().unwrap().is_none());
    assert_eq!(svc.change_counter(), 3);
    assert_eq!(changes.load(Ordering::Acquire), 2);
}

#[test]
fn satellite_refuses_start_with_connect_at_hq() {
    let sat = TestSatellite::new();
    let office = Arc::new(sat.office);
    let fake = Arc::new(FakeGitHubHttpClient::new());
    let svc = GitHubService::with_http_client(office, fake);

    let err = svc
        .start("01950000-0000-7000-8000-000000000001")
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidRequest);
    assert!(
        err.message.contains("connect at HQ"),
        "unexpected satellite error: {}",
        err.message
    );
}

struct BlockingTokenClient {
    poll_entered_tx: Mutex<Option<mpsc::Sender<()>>>,
    allow_return_rx: Mutex<Option<mpsc::Receiver<()>>>,
}

impl GitHubHttpClient for BlockingTokenClient {
    fn send(&self, req: &GitHubHttpRequest) -> Result<GitHubHttpResponse, GitHubError> {
        let path = req.endpoint().path_without_query();
        match path {
            "/login/device/code" => Ok(GitHubHttpResponse::new(
                200,
                br#"{"device_code":"dc_race","user_code":"RACE-0001","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#.to_vec(),
            )),
            "/login/oauth/access_token" => {
                if let Some(tx) = self.poll_entered_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = self.allow_return_rx.lock().unwrap().take() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(GitHubHttpResponse::new(
                    200,
                    br#"{"access_token":"ghu_race_token_must_not_persist","token_type":"bearer"}"#
                        .to_vec(),
                ))
            }
            "/user" => Ok(GitHubHttpResponse::new(
                200,
                br#"{"login":"acme-agents","id":1001}"#.to_vec(),
            )),
            _ => Err(GitHubError::NotFound),
        }
    }
}

#[test]
fn disconnect_during_in_flight_poll_never_reconnects_or_writes_vault() {
    let (office, owner, _) = make_hq_with_member();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let http = Arc::new(BlockingTokenClient {
        poll_entered_tx: Mutex::new(Some(entered_tx)),
        allow_return_rx: Mutex::new(Some(release_rx)),
    });
    let clock = Arc::new(FakeClock::new());
    let svc = Arc::new(
        GitHubService::with_http_client(Arc::clone(&office), http)
            .with_clock(Arc::clone(&clock) as _),
    );

    svc.start(&owner).unwrap();
    clock.advance(Duration::from_secs(5));

    let svc_bg = Arc::clone(&svc);
    let owner_bg = owner.clone();
    let poll_thread = std::thread::spawn(move || svc_bg.status(&owner_bg));

    // Wait until status() is blocked inside the outbound GitHub HTTP call.
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("status poll entered HTTP client");

    // Disconnect succeeds while the poll is in flight (mutex is not held across network I/O).
    let disc = svc.disconnect(&owner).unwrap();
    assert_eq!(disc.account.state, GitHubConnectionState::Disconnected);

    // Release the in-flight poll; it receives a valid token + /user, then re-checks flow_id and drops it.
    release_tx.send(()).unwrap();
    let poll_view = poll_thread.join().unwrap().unwrap();
    assert_eq!(poll_view.state, GitHubConnectionState::Disconnected);

    // Vault must remain absent and service remains disconnected.
    assert!(!agent_vault_path(&office).exists());
    assert!(svc.agent_token().unwrap().is_none());
    assert_eq!(
        svc.status(&owner).unwrap().state,
        GitHubConnectionState::Disconnected
    );
}

#[test]
fn adversarial_echoed_token_in_error_body_never_appears_in_results_errors_or_debug() {
    let (office, owner, _) = make_hq_with_member();
    let sentinel = "ghu_ADVERSARIAL_ECHO_TOKEN_999999";
    let fake = Arc::new(FakeGitHubHttpClient::new());
    let clock = Arc::new(FakeClock::new());

    fake.on_json(
        HttpMethod::Post,
        "https://github.com/login/device/code",
        200,
        r#"{"device_code":"dc_adv","user_code":"ADV-0001","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#,
    );
    fake.on_json(
        HttpMethod::Post,
        "https://github.com/login/oauth/access_token",
        200,
        format!(r#"{{"access_token":"{sentinel}","token_type":"bearer"}}"#),
    );
    fake.on_json(
        HttpMethod::Get,
        "https://api.github.com/user",
        500,
        format!(r#"{{"message":"echo {sentinel}"}}"#),
    );

    let svc = GitHubService::with_http_client(Arc::clone(&office), Arc::clone(&fake) as _)
        .with_clock(Arc::clone(&clock) as _);
    let started = svc.start(&owner).unwrap();
    assert!(!format!("{started:?}").contains(sentinel));
    assert!(!format!("{svc:?}").contains(sentinel));

    clock.advance(Duration::from_secs(5));
    let view = svc.status(&owner).unwrap();
    assert_eq!(view.state, GitHubConnectionState::Disconnected);
    assert_eq!(view.last_error, Some(GitHubConnectionError::Failed));
    assert!(!format!("{view:?}").contains(sentinel));
    assert!(!serde_json::to_string(&view).unwrap().contains(sentinel));

    // Also verify start error body echoing a secret never leaks into ApiError text.
    let fake_err = Arc::new(FakeGitHubHttpClient::new());
    fake_err.on_json(
        HttpMethod::Post,
        "https://github.com/login/device/code",
        502,
        format!(r#"{{"error":"boom {sentinel}"}}"#),
    );
    let svc_err = GitHubService::with_http_client(office, fake_err);
    let err = svc_err.start(&owner).unwrap_err();
    assert!(!err.message.contains(sentinel));
    assert!(!format!("{err:?}").contains(sentinel));
}

#[test]
fn terminal_expired_and_denied_outcomes_set_last_error_and_clear_pending() {
    let (office, owner, _) = make_hq_with_member();
    for (body, expected_err) in [
        (
            r#"{"error":"access_denied"}"#,
            GitHubConnectionError::Denied,
        ),
        (
            r#"{"error":"expired_token"}"#,
            GitHubConnectionError::Expired,
        ),
    ] {
        let fake = Arc::new(FakeGitHubHttpClient::new());
        let clock = Arc::new(FakeClock::new());
        fake.on_json(
            HttpMethod::Post,
            "https://github.com/login/device/code",
            200,
            r#"{"device_code":"dc_term","user_code":"TERM-1","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#,
        );
        fake.on_json(
            HttpMethod::Post,
            "https://github.com/login/oauth/access_token",
            200,
            body,
        );
        let svc = GitHubService::with_http_client(Arc::clone(&office), fake)
            .with_clock(Arc::clone(&clock) as _);
        svc.start(&owner).unwrap();
        clock.advance(Duration::from_secs(5));
        let view = svc.status(&owner).unwrap();
        assert_eq!(view.state, GitHubConnectionState::Disconnected);
        assert_eq!(view.last_error, Some(expected_err));
    }
}
