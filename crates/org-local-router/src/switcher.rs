//! Machine HQ Switcher, single-HQ apex redirect, and calm HTML error pages (`ADR-0047` §2.5).
//!
//! Zero external assets or scripts: every response carries a strict CSP (`default-src 'none';
//! style-src 'unsafe-inline'`) and escapes all dynamic values before HTML rendering.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::header::{self, HeaderValue};
use hyper::{Method, Response, StatusCode};
use org_local_ingress::registry::{list_routes, HqRouteEntry};
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use tokio::time;

const SWITCHER_CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const PROBE_TTL: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT: Duration = Duration::from_millis(100);
const MAX_PROBED_ROUTES: usize = 32;

pub(crate) type RouterBody = BoxBody<Bytes, hyper::Error>;

/// Short-lived cache for bounded parallel HQ Unix-socket reachability probes (2s TTL).
#[derive(Default)]
pub(crate) struct ProbeCache {
    cached: Mutex<Option<CachedProbes>>,
}

struct CachedProbes {
    at: Instant,
    reachable: HashMap<String, bool>,
}

impl ProbeCache {
    pub(crate) async fn reachability(
        &self,
        routes: &[HqRouteEntry],
        expected_uid: u32,
    ) -> HashMap<String, bool> {
        // Hold the async mutex across the bounded <=100ms probe wave for single-flight coalescing:
        // concurrent requests arriving on a cold/expired cache share one probe wave instead of
        // multiplying blocking connects against each HQ's Unix socket.
        let mut guard = self.cached.lock().await;
        if let Some(entry) = guard.as_ref() {
            if entry.at.elapsed() < PROBE_TTL
                && routes
                    .iter()
                    .take(MAX_PROBED_ROUTES)
                    .all(|r| entry.reachable.contains_key(&r.instance_name))
            {
                return entry.reachable.clone();
            }
        }

        let mut set = JoinSet::new();
        for route in routes.iter().take(MAX_PROBED_ROUTES) {
            let name = route.instance_name.clone();
            let socket = route.upstream_socket.clone();
            set.spawn(async move {
                let alive = time::timeout(
                    PROBE_TIMEOUT,
                    tokio::task::spawn_blocking(move || {
                        org_socket::local::connect_same_uid_async(&socket, expected_uid).is_ok()
                    }),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(false);
                (name, alive)
            });
        }

        let mut map = HashMap::with_capacity(routes.len());
        while let Some(joined) = set.join_next().await {
            if let Ok((name, alive)) = joined {
                map.insert(name, alive);
            }
        }

        *guard = Some(CachedProbes {
            at: Instant::now(),
            reachable: map.clone(),
        });
        map
    }
}

/// Handles apex `https://<base_domain>` and `/__hqs` requests.
///
/// - Only `GET` and `HEAD` are permitted (`405` otherwise).
/// - `/__hqs` (or `/__hqs/`) ALWAYS renders the Machine HQ Switcher.
/// - Any other path on the apex:
///   - `0` registered HQs -> calm empty-state page (`200 OK`).
///   - `1` registered HQ -> `302 Found` redirect to `https://<name>.<base_domain><path_and_query>`.
///   - `2+` registered HQs -> Machine HQ Switcher (`200 OK`).
pub(crate) async fn handle_apex_request(
    method: &Method,
    path_and_query: &str,
    state_dir: &Path,
    expected_uid: u32,
    base_domain: &str,
    probes: &Arc<ProbeCache>,
) -> Response<RouterBody> {
    if method != Method::GET && method != Method::HEAD {
        return method_not_allowed();
    }
    let head_only = method == Method::HEAD;

    let routes = match list_routes(state_dir, expected_uid) {
        Ok(routes) => routes,
        Err(err) => {
            tracing::warn!(error = %err, "failed to list local-ingress routes for switcher");
            Vec::new()
        }
    };

    let path_only = path_and_query
        .split_once('?')
        .map_or(path_and_query, |(p, _)| p);
    let force_switcher = path_only == "/__hqs" || path_only == "/__hqs/";

    if !force_switcher && routes.len() == 1 {
        let slug = &routes[0].instance_name;
        let location = format!("https://{slug}.{base_domain}{path_and_query}");
        return redirect_response(StatusCode::FOUND, &location);
    }

    let reachable = probes.reachability(&routes, expected_uid).await;
    let html = render_switcher_html(&routes, &reachable, base_domain);
    html_response(StatusCode::OK, html, head_only)
}

/// Calm `503 Service Unavailable` page when an HQ is registered but its process is stopped.
pub(crate) fn stopped_hq_response(
    slug: &str,
    base_domain: &str,
    head_only: bool,
) -> Response<RouterBody> {
    let start_cmd = if slug == org_local_ingress::DEFAULT_HQ_SLUG {
        "agentic-org start".to_owned()
    } else {
        format!("agentic-org start --name {slug}")
    };
    let escaped_slug = html_escape(slug);
    let escaped_cmd = html_escape(&start_cmd);
    let switcher_href = html_escape(&format!("https://{base_domain}/__hqs"));
    let body = format!(
        "<h1>HQ &ldquo;{escaped_slug}&rdquo; is stopped</h1>\
         <p class=\"lead\">This HQ is registered on your machine, but its service is not currently running.</p>\
         <p>Start it in your terminal:</p>\
         <pre><code>{escaped_cmd}</code></pre>\
         <p class=\"actions\"><a class=\"btn\" href=\"\">Retry</a> \
         <a class=\"link\" href=\"{switcher_href}\">View all HQs</a></p>"
    );
    html_response(
        StatusCode::SERVICE_UNAVAILABLE,
        wrap_page(&format!("{slug} is stopped — Agentic Org"), &body),
        head_only,
    )
}

/// Calm `404 Not Found` page when a subdomain is not registered in `routes/`.
pub(crate) fn unknown_hq_response(
    slug: &str,
    base_domain: &str,
    head_only: bool,
) -> Response<RouterBody> {
    let escaped_slug = html_escape(slug);
    let switcher_href = html_escape(&format!("https://{base_domain}/__hqs"));
    let body = format!(
        "<h1>No HQ named &ldquo;{escaped_slug}&rdquo;</h1>\
         <p class=\"lead\">There is no local HQ registered for this subdomain on your machine.</p>\
         <p class=\"actions\"><a class=\"btn\" href=\"{switcher_href}\">Open HQ Switcher</a></p>"
    );
    html_response(
        StatusCode::NOT_FOUND,
        wrap_page(&format!("Unknown HQ — {slug}"), &body),
        head_only,
    )
}

pub(crate) fn plain_status_response(status: StatusCode, msg: &'static str) -> Response<RouterBody> {
    let mut resp = Response::new(full_body(Bytes::from_static(msg.as_bytes())));
    *resp.status_mut() = status;
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub(crate) fn redirect_response(status: StatusCode, location: &str) -> Response<RouterBody> {
    let Ok(loc) = HeaderValue::from_str(location) else {
        return plain_status_response(StatusCode::BAD_REQUEST, "invalid redirect target\n");
    };
    let mut resp = Response::new(full_body(Bytes::new()));
    *resp.status_mut() = status;
    let headers = resp.headers_mut();
    headers.insert(header::LOCATION, loc);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

fn method_not_allowed() -> Response<RouterBody> {
    let mut resp = plain_status_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed\n");
    resp.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
    resp
}

fn html_response(status: StatusCode, html: String, head_only: bool) -> Response<RouterBody> {
    let bytes = if head_only {
        Bytes::new()
    } else {
        Bytes::from(html)
    };
    let mut resp = Response::new(full_body(bytes));
    *resp.status_mut() = status;
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SWITCHER_CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub(crate) fn full_body(bytes: Bytes) -> RouterBody {
    Full::new(bytes).map_err(|never| match never {}).boxed()
}

fn render_switcher_html(
    routes: &[HqRouteEntry],
    reachable: &HashMap<String, bool>,
    base_domain: &str,
) -> String {
    let mut cards = String::new();
    if routes.is_empty() {
        cards.push_str(
            "<div class=\"empty\">\
               <p>No HQs are currently registered with the local router.</p>\
               <pre><code>agentic-org setup</code></pre>\
             </div>",
        );
    } else {
        cards.push_str("<ul class=\"hq-list\">");
        for route in routes {
            let slug = html_escape(&route.instance_name);
            let host = html_escape(&format!("{}.{base_domain}", route.instance_name));
            let href = html_escape(&format!("https://{}.{base_domain}/", route.instance_name));
            let is_running = reachable
                .get(&route.instance_name)
                .copied()
                .unwrap_or(false);
            let (badge_class, badge_label) = if is_running {
                ("badge running", "Running")
            } else {
                ("badge stopped", "Stopped")
            };
            cards.push_str(&format!(
                "<li><a class=\"card\" href=\"{href}\">\
                   <div class=\"card-head\">\
                     <span class=\"name\">{slug}</span>\
                     <span class=\"{badge_class}\">{badge_label}</span>\
                   </div>\
                   <div class=\"host\">https://{host}</div>\
                 </a></li>"
            ));
        }
        cards.push_str("</ul>");
    }

    let domain_escaped = html_escape(base_domain);
    let body = format!(
        "<h1>Agentic Org HQs</h1>\
         <p class=\"lead\">Choose an HQ hosted on this machine ({domain_escaped}).</p>\
         {cards}"
    );
    wrap_page("Agentic Org — HQs on this machine", &body)
}

fn wrap_page(title: &str, body_html: &str) -> String {
    let escaped_title = html_escape(title);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{escaped_title}</title>\
         <style>\
         :root{{color-scheme:light dark;--bg:#f8fafc;--card:#ffffff;--fg:#0f172a;--muted:#475569;--border:#e2e8f0;--accent:#2563eb;--ok:#15803d;--ok-bg:#dcfce7;--off:#64748b;--off-bg:#f1f5f9}}\
         @media(prefers-color-scheme:dark){{:root{{--bg:#0b1120;--card:#111827;--fg:#f1f5f9;--muted:#94a3b8;--border:#1e293b;--accent:#60a5fa;--ok:#86efac;--ok-bg:#14532d;--off:#94a3b8;--off-bg:#1e293b}}}}\
         *{{box-sizing:border-box}}body{{margin:0;min-height:100vh;display:grid;place-items:center;padding:24px;background:var(--bg);color:var(--fg);font:15px/1.5 -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif}}\
         main{{width:100%;max-width:540px}}h1{{margin:0 0 6px;font-size:1.5rem;letter-spacing:-0.02em}}.lead{{margin:0 0 24px;color:var(--muted)}}\
         .hq-list{{list-style:none;margin:0;padding:0;display:grid;gap:12px}}\
         .card{{display:block;padding:16px 18px;border:1px solid var(--border);border-radius:12px;background:var(--card);color:inherit;text-decoration:none;transition:border-color .15s}}\
         .card:hover{{border-color:var(--accent)}}.card-head{{display:flex;align-items:center;justify-content:space-between;gap:12px}}\
         .name{{font-weight:600;font-size:1.05rem}}.host{{margin-top:4px;font-size:.9rem;color:var(--muted)}}\
         .badge{{font-size:.75rem;font-weight:600;padding:2px 9px;border-radius:999px}}\
         .badge.running{{color:var(--ok);background:var(--ok-bg)}}.badge.stopped{{color:var(--off);background:var(--off-bg)}}\
         pre{{padding:12px 14px;border:1px solid var(--border);border-radius:8px;background:var(--card);overflow-x:auto}}\
         .empty{{padding:20px;border:1px dashed var(--border);border-radius:12px;background:var(--card)}}\
         .actions{{margin-top:20px;display:flex;gap:14px;align-items:center}}\
         .btn{{display:inline-block;padding:8px 16px;border-radius:8px;background:var(--accent);color:#fff;text-decoration:none;font-weight:600}}\
         .link{{color:var(--accent);text-decoration:none}}\
         </style></head><body><main>{body_html}</main></body></html>"
    )
}

pub(crate) fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}
