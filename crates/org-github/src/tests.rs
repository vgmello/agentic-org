use zeroize::Zeroizing;

use crate::config::{validate_html_url, ValidatedApiBaseUrl, ValidatedRepoSlug};
use crate::http::{parse_curl_output, GitHubHttpRequest, HttpMethod, DEFAULT_HTTP_TIMEOUT};
use crate::sanitize::{sanitize_github_body, sanitize_github_meta};

#[test]
fn ssrf_api_base_url_and_repo_slug_validation_fail_closed() {
    let default = ValidatedApiBaseUrl::parse_or_default(None).unwrap();
    assert_eq!(default.as_str(), "https://api.github.com");

    let ghe = ValidatedApiBaseUrl::parse("https://github.acme.example/api/v3/").unwrap();
    assert_eq!(ghe.as_str(), "https://github.acme.example/api/v3");

    for bad in [
        "http://api.github.com",
        "https://localhost",
        "https://sub.localhost",
        "https://host.internal",
        "https://127.0.0.1",
        "https://169.254.169.254/latest/meta-data",
        "https://10.0.0.1",
        "https://172.16.0.5",
        "https://192.168.1.10",
        "https://100.64.0.1",
        "https://[::1]",
        "https://[fc00::1]",
        "https://[fe80::1]",
        "https://[::ffff:127.0.0.1]",
        "https://[2002:7f00:0001::1]",
        "https://[2002:a9fe:a9fe::1]",
        "https://[2001:0000:4136:e378:8000:63bf:3fff:fdd2]",
        "https://[2001::1]",
        "https://[2001:db8::1]",
        "https://[2001:db8:abcd::42]",
        "https://0x7f000001",
        "https://2130706433",
        "https://user:pass@api.github.com",
        "https://api.github.com?foo=bar",
        "https://api.github.com#frag",
        "https://api.github.com/api/../admin",
        "https://api.github.com/%2e%2e/admin",
    ] {
        assert!(
            ValidatedApiBaseUrl::parse(bad).is_err(),
            "expected SSRF/malformed URL to be rejected: {bad}"
        );
    }

    assert_eq!(
        ValidatedApiBaseUrl::parse("https://[2001:4860:4860::8888]")
            .unwrap()
            .as_str(),
        "https://[2001:4860:4860::8888]"
    );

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
    assert_eq!(
        validate_html_url("https://github.com/acme/repo/pull/1").as_deref(),
        Some("https://github.com/acme/repo/pull/1")
    );
}

#[test]
fn http_request_debug_redacts_bearer_token() {
    let req_dbg = format!(
        "{:?}",
        GitHubHttpRequest {
            method: HttpMethod::Get,
            url: "https://api.github.com/repos/acme/repo".into(),
            bearer_token: Zeroizing::new("ghu_secret_token_12345678".into()),
            json_body: None,
            timeout: DEFAULT_HTTP_TIMEOUT,
        }
    );
    assert!(!req_dbg.contains("ghu_secret_token_12345678"));
}

#[test]
fn utf8_and_fence_sanitization_behave_precisely() {
    let multi = sanitize_github_meta(&"é".repeat(50), 20);
    assert!(multi.len() <= 20);
    let body = sanitize_github_body("line1\n=== BREAK ===\nline2", 128);
    assert!(!body.contains("==="));
}

#[test]
fn parse_curl_output_splits_status_and_rejects_malformed() {
    let ok = parse_curl_output(b"{\"ok\":true}\n201").unwrap();
    assert_eq!(ok.status, 201);
    assert_eq!(ok.body, b"{\"ok\":true}");
    assert!(parse_curl_output(b"no-newline").is_err());
    assert!(parse_curl_output(b"body\nnot-a-code").is_err());
}
