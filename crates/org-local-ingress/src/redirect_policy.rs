//! Pure HTTP-to-HTTPS redirect policy evaluated inside confined `agentic-org-web` (ADR-0046,
//! ADR-0008). Never runs in unconfined `org-host`.

use crate::{origin_for_domain, validate_instance_slug, LOCAL_DOMAIN};

/// Upper bound on an accepted origin-form request target.
pub const MAX_TARGET_LEN: usize = 8 * 1024;

/// Which confined redirect listener received the HTTP request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirectListenerKind {
    /// Port `:80` on `127.0.0.2` (`308 Permanent Redirect`).
    Http80,
    /// Legacy Tier-1 loopback HTTP listener (`302 Found`).
    LegacyTier1 { port: u16 },
}

/// Deterministic HTTP response decision for a confined redirect listener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RedirectDecision {
    /// Redirect to `location` with `status` (`308` on `:80`, `302` on legacy Tier-1).
    Redirect { status: u16, location: String },
    /// `405 Method Not Allowed` with `Allow: GET, HEAD`.
    MethodNotAllowed,
    /// `400 Bad Request` (unknown/missing/duplicate `Host`, non-origin-form target, `CONNECT`, or
    /// control/CR/LF characters).
    BadRequest,
}

/// Evaluates the strict ADR-0046 redirect policy for `agentic-org.internal`.
pub fn decide_redirect(
    method: &str,
    raw_target: &str,
    host_headers: &[&str],
    kind: RedirectListenerKind,
) -> RedirectDecision {
    decide_redirect_for_domain(method, raw_target, host_headers, kind, LOCAL_DOMAIN)
}

/// Evaluates the strict ADR-0046 / TASK-381 redirect policy for `target_domain`
/// (`agentic-org.internal` or `<name>.agentic-org.internal`).
///
/// Rules:
/// - `CONNECT` -> `400 Bad Request`.
/// - Exactly one `Host` header matching the listener's exact allowlist (`<target_domain>` or
///   `<target_domain>:80` on `:80`; `127.0.0.1:<port>` or `localhost:<port>` on legacy Tier-1).
/// - Request target must be strict origin-form: starts with `/`, never `//` or `/\`, no CR/LF,
///   NUL, whitespace, or ASCII control bytes, and `<= MAX_TARGET_LEN`. Otherwise -> `400`.
/// - `GET` and `HEAD` -> `308 Permanent Redirect` (`:80`) or `302 Found` (legacy Tier-1) to
///   `https://<target_domain><path_and_query>`.
/// - Any other HTTP method (`POST`, `PATCH`, `PUT`, `DELETE`, `OPTIONS`, ...) -> `405`.
pub fn decide_redirect_for_domain(
    method: &str,
    raw_target: &str,
    host_headers: &[&str],
    kind: RedirectListenerKind,
    target_domain: &str,
) -> RedirectDecision {
    if method.eq_ignore_ascii_case("CONNECT") {
        return RedirectDecision::BadRequest;
    }
    let [host] = host_headers else {
        return RedirectDecision::BadRequest;
    };
    let Some(redirect_host) = allowed_redirect_host(host, kind, target_domain) else {
        return RedirectDecision::BadRequest;
    };
    if !is_safe_origin_form_target(raw_target) {
        return RedirectDecision::BadRequest;
    }
    match method {
        "GET" | "HEAD" => {
            let status = match kind {
                RedirectListenerKind::Http80 => 308,
                RedirectListenerKind::LegacyTier1 { .. } => 302,
            };
            let target_origin = origin_for_domain(&redirect_host);
            RedirectDecision::Redirect {
                status,
                location: format!("{target_origin}{raw_target}"),
            }
        }
        _ => RedirectDecision::MethodNotAllowed,
    }
}

/// Validates the incoming `Host` header and returns the canonical lowercase redirect hostname.
///
/// - `Http80` (shared machine router on `127.0.0.2:80`): accepts `<base_domain>` OR any single
///   valid `<label>.<base_domain>` (with optional `:80`) and redirects to `https://<host>`.
/// - `LegacyTier1 { port }`: accepts `127.0.0.1:<port>` or `localhost:<port>` and redirects to
///   `https://<target_domain>` (the HQ's canonical hostname).
fn allowed_redirect_host(
    host: &str,
    kind: RedirectListenerKind,
    target_domain: &str,
) -> Option<String> {
    if host.is_empty() || target_domain.is_empty() || host.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return None;
    }
    match kind {
        RedirectListenerKind::Http80 => {
            let bare = host.strip_suffix(":80").unwrap_or(host);
            let lower = bare.to_ascii_lowercase();
            let base = target_domain.to_ascii_lowercase();
            if lower == base {
                return Some(base);
            }
            let suffix = format!(".{base}");
            let label = lower.strip_suffix(&suffix)?;
            validate_instance_slug(label).ok()?;
            Some(lower)
        }
        RedirectListenerKind::LegacyTier1 { port } => {
            let (name, port_str) = host.rsplit_once(':')?;
            if port_str == port.to_string()
                && (name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost"))
            {
                Some(target_domain.to_ascii_lowercase())
            } else {
                None
            }
        }
    }
}

fn is_safe_origin_form_target(target: &str) -> bool {
    if target.is_empty() || target.len() > MAX_TARGET_LEN {
        return false;
    }
    if !target.starts_with('/') || target.starts_with("//") || target.starts_with("/\\") {
        return false;
    }
    !target
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || b == b'\r' || b == b'\n')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_get_and_head_on_port_80_with_308() {
        for method in ["GET", "HEAD"] {
            assert_eq!(
                decide_redirect(
                    method,
                    "/org/1/inbox?tab=unread",
                    &["agentic-org.internal"],
                    RedirectListenerKind::Http80
                ),
                RedirectDecision::Redirect {
                    status: 308,
                    location: "https://agentic-org.internal/org/1/inbox?tab=unread".to_owned(),
                }
            );
            assert_eq!(
                decide_redirect(
                    method,
                    "/",
                    &["AGENTIC-ORG.INTERNAL:80"],
                    RedirectListenerKind::Http80
                ),
                RedirectDecision::Redirect {
                    status: 308,
                    location: "https://agentic-org.internal/".to_owned(),
                }
            );
        }
    }

    #[test]
    fn redirects_get_and_head_on_legacy_tier1_with_302() {
        let kind = RedirectListenerKind::LegacyTier1 { port: 7420 };
        for host in ["127.0.0.1:7420", "localhost:7420", "LOCALHOST:7420"] {
            assert_eq!(
                decide_redirect("GET", "/settings", &[host], kind),
                RedirectDecision::Redirect {
                    status: 302,
                    location: "https://agentic-org.internal/settings".to_owned(),
                }
            );
        }
    }

    #[test]
    fn refuses_non_get_head_methods_with_405() {
        for method in ["POST", "PATCH", "PUT", "DELETE", "OPTIONS", "TRACE"] {
            assert_eq!(
                decide_redirect(
                    method,
                    "/api/v1/login",
                    &["agentic-org.internal"],
                    RedirectListenerKind::Http80
                ),
                RedirectDecision::MethodNotAllowed
            );
        }
    }

    #[test]
    fn refuses_unknown_missing_or_duplicate_host_with_400() {
        // Shared machine router `:80` redirects valid 1-label HQ subdomains (`default`, `lab`).
        assert_eq!(
            decide_redirect(
                "GET",
                "/inbox",
                &["App.agentic-org.internal:80"],
                RedirectListenerKind::Http80
            ),
            RedirectDecision::Redirect {
                status: 308,
                location: "https://app.agentic-org.internal/inbox".to_owned(),
            }
        );
        for hosts in [
            &[][..],
            &["evil.com"][..],
            &["agentic-org.internal:8080"][..],
            &["a.b.agentic-org.internal"][..],
            &["apps.agentic-org.internal"][..],
            &["-bad.agentic-org.internal"][..],
            &["127.0.0.1:7420"][..],
            &["agentic-org.internal", "agentic-org.internal"][..],
        ] {
            assert_eq!(
                decide_redirect("GET", "/", hosts, RedirectListenerKind::Http80),
                RedirectDecision::BadRequest
            );
        }

        let legacy = RedirectListenerKind::LegacyTier1 { port: 7420 };
        for hosts in [
            &["127.0.0.1:9999"][..],
            &["localhost"][..],
            &["agentic-org.internal"][..],
        ] {
            assert_eq!(
                decide_redirect("GET", "/", hosts, legacy),
                RedirectDecision::BadRequest
            );
        }
    }

    #[test]
    fn refuses_non_origin_form_open_redirect_connect_and_crlf_targets() {
        assert_eq!(
            decide_redirect(
                "CONNECT",
                "agentic-org.internal:443",
                &["agentic-org.internal"],
                RedirectListenerKind::Http80
            ),
            RedirectDecision::BadRequest
        );
        for bad_target in [
            "",
            "*",
            "http://evil.com/path",
            "https://agentic-org.internal/",
            "//evil.com/phish",
            "/\\evil.com",
            "/ok\r\nX-Injected: 1",
            "/ok\nSet-Cookie: x=1",
            "/with space",
            "/with\0nul",
        ] {
            assert_eq!(
                decide_redirect(
                    "GET",
                    bad_target,
                    &["agentic-org.internal"],
                    RedirectListenerKind::Http80
                ),
                RedirectDecision::BadRequest,
                "target {bad_target:?} must be refused"
            );
        }
        let oversized = format!("/{}", "a".repeat(MAX_TARGET_LEN));
        assert_eq!(
            decide_redirect(
                "GET",
                &oversized,
                &["agentic-org.internal"],
                RedirectListenerKind::Http80
            ),
            RedirectDecision::BadRequest
        );
    }

    #[test]
    fn redirects_named_instance_domain_and_rejects_cross_instance_host() {
        let domain = "lab.agentic-org.internal";
        assert_eq!(
            decide_redirect_for_domain(
                "GET",
                "/org/1",
                &["lab.agentic-org.internal"],
                RedirectListenerKind::Http80,
                domain,
            ),
            RedirectDecision::Redirect {
                status: 308,
                location: "https://lab.agentic-org.internal/org/1".to_owned(),
            }
        );
        assert_eq!(
            decide_redirect_for_domain(
                "HEAD",
                "/settings",
                &["127.0.0.1:7421"],
                RedirectListenerKind::LegacyTier1 { port: 7421 },
                domain,
            ),
            RedirectDecision::Redirect {
                status: 302,
                location: "https://lab.agentic-org.internal/settings".to_owned(),
            }
        );
        assert_eq!(
            decide_redirect_for_domain(
                "GET",
                "/",
                &["agentic-org.internal"],
                RedirectListenerKind::Http80,
                domain,
            ),
            RedirectDecision::BadRequest,
            "default domain host must be rejected on a named instance's :80 redirect"
        );
    }
}
