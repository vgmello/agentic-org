use std::net::{IpAddr, Ipv4Addr};

use zeroize::Zeroizing;

use crate::config::{is_disallowed_ip, validate_html_url, ValidatedRepoSlug};
use crate::device::{
    fetch_authenticated_user, poll_device_token, start_device_flow, DeviceFlowFailure,
    DevicePollOutcome, DEVICE_GRANT_TYPE, MAX_DEVICE_RESPONSE_BYTES, MAX_POLL_INTERVAL_SECS,
    MIN_POLL_INTERVAL_SECS, PUBLIC_APP_CLIENT_ID,
};
use crate::http::{
    build_curl_stdin_config, parse_curl_output, validate_request, AcceptHeader, Endpoint,
    GitHubHttpRequest, GitHubHttpResponse, HttpAuth, HttpMethod, LoginEndpoint,
    DEFAULT_HTTP_TIMEOUT, MAX_GITHUB_HTTP_RESPONSE_BYTES,
};
use crate::sanitize::{sanitize_github_body, sanitize_github_meta};
use crate::testkit::FakeGitHubHttpClient;

#[test]
fn ssrf_ip_blocklist_html_url_and_repo_slug_validation_fail_closed() {
    for disallowed in [
        "127.0.0.1",
        "169.254.169.254",
        "10.0.0.1",
        "172.16.0.5",
        "192.168.1.10",
        "100.64.0.1",
        "::1",
        "fc00::1",
        "fe80::1",
        "::ffff:127.0.0.1",
        "2002:7f00:0001::1",
        "2001:0000:4136:e378:8000:63bf:3fff:fdd2",
        "2001:db8::1",
    ] {
        let ip: IpAddr = disallowed.parse().unwrap();
        assert!(is_disallowed_ip(ip), "expected SSRF IP rejected: {ip}");
    }
    assert!(!is_disallowed_ip("140.82.121.4".parse().unwrap()));
    assert!(!is_disallowed_ip("2001:4860:4860::8888".parse().unwrap()));

    let slug = ValidatedRepoSlug::new("acme-org", "agentic_org.rs").unwrap();
    assert_eq!(slug.full_name(), "acme-org/agentic_org.rs");
    for bad in [
        "../etc/passwd",
        "acme/..",
        "acme/.git",
        "-bad/repo",
        "acme/a/b",
        "acme/repo\n",
        "noslash",
    ] {
        assert!(
            ValidatedRepoSlug::parse_full_name(bad).is_err(),
            "expected malformed slug to be rejected: {bad}"
        );
    }

    assert_eq!(validate_html_url("javascript:alert(1)"), None);
    assert_eq!(
        validate_html_url("http://github.com/acme/repo/pull/1"),
        None
    );
    assert_eq!(validate_html_url("https://127.0.0.1/pull/1"), None);
    assert_eq!(validate_html_url("https://localhost/pull/1"), None);
    assert_eq!(
        validate_html_url("https://user:pass@github.com/acme/repo"),
        None
    );
    assert_eq!(
        validate_html_url("https://github.com/acme/repo/pull/1").as_deref(),
        Some("https://github.com/acme/repo/pull/1")
    );
}

#[test]
fn http_request_debug_shows_host_and_path_only_never_query_token_or_body() {
    let api_req = GitHubHttpRequest::api(
        HttpMethod::Get,
        "/repos/acme/repo/pulls?head=acme:secret-branch&token=leak_query_value",
        Zeroizing::new("ghu_secret_token_12345678".into()),
        Some(Zeroizing::new(
            "{\"device_code\":\"dc_secret_body\"}".into(),
        )),
        DEFAULT_HTTP_TIMEOUT,
    )
    .unwrap();
    let dbg = format!("{api_req:?}");
    assert!(dbg.contains("https://api.github.com/repos/acme/repo/pulls"));
    assert!(!dbg.contains("leak_query_value"));
    assert!(!dbg.contains("secret-branch"));
    assert!(!dbg.contains("ghu_secret_token_12345678"));
    assert!(!dbg.contains("dc_secret_body"));

    let login_req = GitHubHttpRequest::login(
        LoginEndpoint::AccessToken,
        Zeroizing::new("{\"device_code\":\"dc_super_secret\"}".into()),
        DEFAULT_HTTP_TIMEOUT,
    )
    .unwrap();
    let login_dbg = format!("{login_req:?}");
    assert!(login_dbg.contains("https://github.com/login/oauth/access_token"));
    assert!(!login_dbg.contains("dc_super_secret"));
}

#[test]
fn transport_refuses_bearer_on_non_api_and_missing_bearer_on_api() {
    let bad_login = GitHubHttpRequest {
        method: HttpMethod::Post,
        endpoint: Endpoint::login(LoginEndpoint::AccessToken),
        auth: HttpAuth::Bearer(Zeroizing::new("ghu_should_never_leave_api".into())),
        accept: AcceptHeader::Json,
        json_body: Some(Zeroizing::new("{}".into())),
        timeout: DEFAULT_HTTP_TIMEOUT,
    };
    assert!(validate_request(&bad_login).is_err());

    let bad_api = GitHubHttpRequest {
        method: HttpMethod::Get,
        endpoint: Endpoint::api("/user").unwrap(),
        auth: HttpAuth::None,
        accept: AcceptHeader::GitHubJson,
        json_body: None,
        timeout: DEFAULT_HTTP_TIMEOUT,
    };
    assert!(validate_request(&bad_api).is_err());

    // Login curl config never includes Authorization and always sends Accept: application/json.
    let login_req = GitHubHttpRequest::login(
        LoginEndpoint::DeviceCode,
        Zeroizing::new("{\"client_id\":\"Iv23lieC6VivWf7jTaKV\"}".into()),
        DEFAULT_HTTP_TIMEOUT,
    )
    .unwrap();
    let cfg = build_curl_stdin_config(
        &login_req,
        "github.com",
        IpAddr::V4(Ipv4Addr::new(140, 82, 121, 4)),
    )
    .unwrap();
    assert!(!cfg.contains("Authorization"));
    assert!(cfg.contains("Accept: application/json"));
    assert!(cfg.contains("url = \"https://github.com/login/device/code\""));
    assert!(cfg.contains("resolve = \"github.com:443:140.82.121.4\""));
}

#[test]
fn device_flow_state_machine_pending_slow_down_token_and_user() {
    let fake = FakeGitHubHttpClient::new();
    fake.on_json(
        HttpMethod::Post,
        "https://github.com/login/device/code",
        200,
        r#"{
            "device_code": "dc_live_12345",
            "user_code": "ABCD-1234",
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
                br#"{"error":"slow_down","interval":12}"#.to_vec(),
            )),
            Ok(GitHubHttpResponse::new(
                200,
                br#"{"error":"slow_down"}"#.to_vec(),
            )),
            Ok(GitHubHttpResponse::new(
                200,
                br#"{"access_token":"ghu_agent_tok_001","refresh_token":"ghr_dropped_refresh","token_type":"bearer"}"#.to_vec(),
            )),
        ],
    );
    fake.on_json(
        HttpMethod::Get,
        "https://api.github.com/user",
        200,
        r#"{"login":"acme-agents","id":424242}"#,
    );

    let start = start_device_flow(&fake, PUBLIC_APP_CLIENT_ID).unwrap();
    assert_eq!(start.user_code, "ABCD-1234");
    assert_eq!(start.verification_uri, "https://github.com/login/device");
    assert_eq!(start.expires_in, 900);
    assert_eq!(start.interval, 5);
    assert!(!format!("{start:?}").contains("dc_live_12345"));

    assert_eq!(
        poll_device_token(&fake, PUBLIC_APP_CLIENT_ID, &start.device_code, 5).unwrap(),
        DevicePollOutcome::AuthorizationPending
    );
    assert_eq!(
        poll_device_token(&fake, PUBLIC_APP_CLIENT_ID, &start.device_code, 5).unwrap(),
        DevicePollOutcome::SlowDown {
            next_interval_secs: 12
        }
    );
    // When slow_down omits interval, add +5 seconds.
    assert_eq!(
        poll_device_token(&fake, PUBLIC_APP_CLIENT_ID, &start.device_code, 12).unwrap(),
        DevicePollOutcome::SlowDown {
            next_interval_secs: 17
        }
    );
    let token =
        match poll_device_token(&fake, PUBLIC_APP_CLIENT_ID, &start.device_code, 17).unwrap() {
            DevicePollOutcome::Token(tok) => {
                assert!(!format!("{:?}", DevicePollOutcome::Token(tok.clone()))
                    .contains("ghu_agent_tok_001"));
                tok
            }
            other => panic!("expected token, got {other:?}"),
        };
    assert_eq!(token.as_str(), "ghu_agent_tok_001");

    let user = fetch_authenticated_user(&fake, token.as_str()).unwrap();
    assert_eq!(user.login, "acme-agents");
    assert_eq!(user.id, 424242);

    // Verify fixed URLs, absence of Authorization on login calls, and presence on /user.
    let calls = fake.calls();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[0].url, "https://github.com/login/device/code");
    assert_eq!(calls[0].bearer_token, None);
    assert_eq!(calls[0].accept, AcceptHeader::Json);
    for call in &calls[1..5] {
        assert_eq!(call.url, "https://github.com/login/oauth/access_token");
        assert_eq!(call.bearer_token, None);
        assert_eq!(call.accept, AcceptHeader::Json);
        let body = call.json_body.as_deref().unwrap();
        assert!(body.contains(DEVICE_GRANT_TYPE));
        assert!(body.contains(PUBLIC_APP_CLIENT_ID));
    }
    assert_eq!(calls[5].url, "https://api.github.com/user");
    assert_eq!(calls[5].bearer_token.as_deref(), Some("ghu_agent_tok_001"));
    assert_eq!(calls[5].accept, AcceptHeader::GitHubJson);
}

#[test]
fn device_flow_error_and_adversarial_responses_fail_closed_without_leaking_body() {
    let sentinel = "ghu_SENTINEL_ECHOED_IN_ERROR_BODY";
    let cases = [
        (
            200,
            r#"{"error":"expired_token"}"#,
            DevicePollOutcome::ExpiredToken,
        ),
        (
            200,
            r#"{"error":"access_denied"}"#,
            DevicePollOutcome::AccessDenied,
        ),
        (
            200,
            r#"{"error":"device_flow_disabled"}"#,
            DevicePollOutcome::Failed(DeviceFlowFailure::DeviceFlowDisabled),
        ),
        (
            200,
            r#"{"error":"incorrect_client_credentials"}"#,
            DevicePollOutcome::Failed(DeviceFlowFailure::IncorrectClientCredentials),
        ),
        (
            200,
            r#"{"error":"incorrect_device_code"}"#,
            DevicePollOutcome::Failed(DeviceFlowFailure::IncorrectDeviceCode),
        ),
        (
            200,
            r#"{"error":"unsupported_grant_type"}"#,
            DevicePollOutcome::Failed(DeviceFlowFailure::UnsupportedGrantType),
        ),
        (
            200,
            r#"{"error":"some_future_unknown_oauth_error"}"#,
            DevicePollOutcome::Failed(DeviceFlowFailure::OtherError),
        ),
        (
            500,
            r#"{"message":"echo ghu_SENTINEL_ECHOED_IN_ERROR_BODY"}"#,
            DevicePollOutcome::Failed(DeviceFlowFailure::HttpStatus(500)),
        ),
        (
            200,
            r#"not-json ghu_SENTINEL_ECHOED_IN_ERROR_BODY"#,
            DevicePollOutcome::Failed(DeviceFlowFailure::MalformedResponse),
        ),
    ];

    for (status, body, expected) in cases {
        let fake = FakeGitHubHttpClient::new();
        fake.on_json(
            HttpMethod::Post,
            "https://github.com/login/oauth/access_token",
            status,
            body,
        );
        let outcome = poll_device_token(&fake, PUBLIC_APP_CLIENT_ID, "dc_1", 5).unwrap();
        assert_eq!(outcome, expected);
        assert!(!format!("{outcome:?}").contains(sentinel));
    }

    // Oversized poll response is rejected cleanly.
    let fake_oversized = FakeGitHubHttpClient::new();
    fake_oversized.on_json(
        HttpMethod::Post,
        "https://github.com/login/oauth/access_token",
        200,
        "x".repeat(MAX_DEVICE_RESPONSE_BYTES + 1),
    );
    assert_eq!(
        poll_device_token(&fake_oversized, PUBLIC_APP_CLIENT_ID, "dc_1", 5).unwrap(),
        DevicePollOutcome::Failed(DeviceFlowFailure::OversizedResponse)
    );

    // /user error body echoing the bearer token never leaks into GitHubError text.
    let fake_user_err = FakeGitHubHttpClient::new();
    fake_user_err.on_json(
        HttpMethod::Get,
        "https://api.github.com/user",
        401,
        format!(r#"{{"message":"bad token {sentinel}"}}"#),
    );
    let err = fetch_authenticated_user(&fake_user_err, sentinel).unwrap_err();
    assert!(!err.to_string().contains(sentinel));
    assert!(!format!("{err:?}").contains(sentinel));

    // Phishing verification_uri outside github.com is refused.
    let fake_phish = FakeGitHubHttpClient::new();
    fake_phish.on_json(
        HttpMethod::Post,
        "https://github.com/login/device/code",
        200,
        r#"{"device_code":"dc","user_code":"AB-CD","verification_uri":"https://evil.example/login/device","expires_in":900,"interval":5}"#,
    );
    assert!(start_device_flow(&fake_phish, PUBLIC_APP_CLIENT_ID).is_err());
}

#[test]
fn utf8_and_fence_sanitization_behave_precisely() {
    let multi = sanitize_github_meta(&"é".repeat(50), 20);
    assert!(multi.len() <= 20);
    let body = sanitize_github_body("line1\n=== BREAK ===\nline2", 128);
    assert!(!body.contains("==="));
}

#[test]
fn parse_curl_output_splits_status_and_rejects_malformed_or_oversized() {
    let ok = parse_curl_output(b"{\"ok\":true}\n201").unwrap();
    assert_eq!(ok.status, 201);
    assert_eq!(ok.body.as_slice(), b"{\"ok\":true}");
    assert!(!format!("{ok:?}").contains("ok"));
    assert!(parse_curl_output(b"no-newline").is_err());
    assert!(parse_curl_output(b"body\nnot-a-code").is_err());

    let mut huge = vec![b'a'; MAX_GITHUB_HTTP_RESPONSE_BYTES + 1];
    huge.extend_from_slice(b"\n200");
    assert!(parse_curl_output(&huge).is_err());
}

#[test]
fn device_flow_clamps_initial_interval_and_enforces_rfc8628_slow_down() {
    for (raw_interval, expected) in [
        ("0", MIN_POLL_INTERVAL_SECS),
        ("1", MIN_POLL_INTERVAL_SECS),
        ("4", MIN_POLL_INTERVAL_SECS),
        ("5", 5),
        ("15", 15),
        ("9999", MAX_POLL_INTERVAL_SECS),
    ] {
        let fake = FakeGitHubHttpClient::new();
        fake.on_json(
            HttpMethod::Post,
            "https://github.com/login/device/code",
            200,
            format!(
                r#"{{"device_code":"dc_clamp","user_code":"CLMP-1","verification_uri":"https://github.com/login/device","expires_in":900,"interval":{raw_interval}}}"#
            ),
        );
        let started = start_device_flow(&fake, PUBLIC_APP_CLIENT_ID).unwrap();
        assert_eq!(
            started.interval, expected,
            "interval={raw_interval} must clamp to {expected}"
        );
    }

    // RFC 8628 §3.5: slow_down must increase interval by at least +5s even when server returns
    // current + 1, and cap at MAX_POLL_INTERVAL_SECS.
    let fake = FakeGitHubHttpClient::new();
    fake.on_sequence(
        HttpMethod::Post,
        "https://github.com/login/oauth/access_token",
        vec![
            Ok(GitHubHttpResponse::new(
                200,
                br#"{"error":"slow_down","interval":6}"#.to_vec(),
            )),
            Ok(GitHubHttpResponse::new(
                200,
                br#"{"error":"slow_down","interval":25}"#.to_vec(),
            )),
            Ok(GitHubHttpResponse::new(
                200,
                br#"{"error":"slow_down","interval":9999}"#.to_vec(),
            )),
        ],
    );
    assert_eq!(
        poll_device_token(&fake, PUBLIC_APP_CLIENT_ID, "dc_clamp", 5).unwrap(),
        DevicePollOutcome::SlowDown {
            next_interval_secs: 10
        }
    );
    assert_eq!(
        poll_device_token(&fake, PUBLIC_APP_CLIENT_ID, "dc_clamp", 10).unwrap(),
        DevicePollOutcome::SlowDown {
            next_interval_secs: 25
        }
    );
    assert_eq!(
        poll_device_token(&fake, PUBLIC_APP_CLIENT_ID, "dc_clamp", 598).unwrap(),
        DevicePollOutcome::SlowDown {
            next_interval_secs: MAX_POLL_INTERVAL_SECS
        }
    );
}

#[test]
fn curl_stdin_config_presizes_zeroizing_buffers_without_reallocation() {
    let token = "t".repeat(2048);
    // Worst-case escaping: every character expands 2x (`"` -> `\"` and `\` -> `\\`).
    let body = "\\\"".repeat(1024);
    let path = "/repos/acme/repo/pulls";
    let req = GitHubHttpRequest::api(
        HttpMethod::Post,
        path,
        Zeroizing::new(token.clone()),
        Some(Zeroizing::new(body.clone())),
        DEFAULT_HTTP_TIMEOUT,
    )
    .unwrap();
    let expected_cap =
        512 + format!("https://api.github.com{path}").len() + token.len() + body.len() * 2;
    let cfg = build_curl_stdin_config(
        &req,
        "api.github.com",
        IpAddr::V4(Ipv4Addr::new(140, 82, 121, 6)),
    )
    .unwrap();
    assert!(cfg.len() <= expected_cap);
    assert_eq!(
        cfg.capacity(),
        expected_cap,
        "Zeroizing config buffer must not reallocate and leave secret copies on the heap"
    );
}
