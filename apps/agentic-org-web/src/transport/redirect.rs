//! Confined HTTP-to-HTTPS redirect listener running inside `agentic-org-web` (ADR-0046,
//! ADR-0008). Parses untrusted HTTP strictly inside Seatbelt/seccomp/Landlock confinement and
//! delegates every decision to `org_local_ingress::redirect_policy::decide_redirect_for_domain`.

use std::convert::Infallible;
use std::io;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::Empty;
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderValue, ALLOW, CACHE_CONTROL, CONNECTION, HOST, LOCATION};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use org_local_ingress::redirect_policy::{
    decide_redirect_for_domain, RedirectDecision, RedirectListenerKind,
};
use tokio::sync::Semaphore;

use super::server::HttpLimits;
use super::write_stall::WriteStall;

const REDIRECT_CONNECTIONS: usize = 64;
const REDIRECT_HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(50);

/// Spawns a confined HTTP/1.1 redirect task on the current Tokio runtime for an already-bound
/// listener received from `org-host` via `SCM_RIGHTS`.
pub(crate) fn spawn_redirect_listener(
    listener: TcpListener,
    kind: RedirectListenerKind,
    target_domain: String,
    limits: HttpLimits,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let capacity = Arc::new(Semaphore::new(REDIRECT_CONNECTIONS.min(limits.connections)));
    let target_domain = Arc::new(target_domain);
    tokio::spawn(async move {
        loop {
            let Ok(permit) = Arc::clone(&capacity).acquire_owned().await else {
                break;
            };
            let (stream, _peer) = match listener.accept().await {
                Ok(pair) => pair,
                Err(_) => {
                    drop(permit);
                    tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                    continue;
                }
            };
            let domain = Arc::clone(&target_domain);
            tokio::spawn(async move {
                let _permit = permit;
                let Ok(stream) = WriteStall::new(stream, limits.write_stall) else {
                    return;
                };
                let io = TokioIo::new(stream);
                let mut builder = http1::Builder::new();
                builder
                    .keep_alive(false)
                    .max_buf_size(limits.header_bytes)
                    .max_headers(limits.header_count)
                    .timer(TokioTimer::new())
                    .header_read_timeout(REDIRECT_HEADER_TIMEOUT.min(limits.header_timeout));
                let _ =
                    builder
                        .serve_connection(
                            io,
                            service_fn(move |req: Request<Incoming>| {
                                let domain = Arc::clone(&domain);
                                async move {
                                    Ok::<_, Infallible>(redirect_response(&req, kind, &domain))
                                }
                            }),
                        )
                        .await;
            });
        }
    });
    Ok(())
}

fn redirect_response(
    req: &Request<Incoming>,
    kind: RedirectListenerKind,
    target_domain: &str,
) -> Response<Empty<Bytes>> {
    let mut hosts = Vec::new();
    for value in req.headers().get_all(HOST) {
        let Ok(text) = value.to_str() else {
            return plain_status(StatusCode::BAD_REQUEST);
        };
        hosts.push(text);
    }
    let raw_target = req.uri().to_string();
    match decide_redirect_for_domain(
        req.method().as_str(),
        &raw_target,
        &hosts,
        kind,
        target_domain,
    ) {
        RedirectDecision::Redirect { status, location } => {
            let Ok(status_code) = StatusCode::from_u16(status) else {
                return plain_status(StatusCode::BAD_REQUEST);
            };
            let Ok(loc) = HeaderValue::from_str(&location) else {
                return plain_status(StatusCode::BAD_REQUEST);
            };
            Response::builder()
                .status(status_code)
                .header(LOCATION, loc)
                .header(CONNECTION, HeaderValue::from_static("close"))
                .header(CACHE_CONTROL, HeaderValue::from_static("no-store"))
                .body(Empty::new())
                .unwrap_or_else(|_| plain_status(StatusCode::BAD_REQUEST))
        }
        RedirectDecision::MethodNotAllowed => Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .header(ALLOW, HeaderValue::from_static("GET, HEAD"))
            .header(CONNECTION, HeaderValue::from_static("close"))
            .header(CACHE_CONTROL, HeaderValue::from_static("no-store"))
            .body(Empty::new())
            .unwrap_or_else(|_| plain_status(StatusCode::METHOD_NOT_ALLOWED)),
        RedirectDecision::BadRequest => plain_status(StatusCode::BAD_REQUEST),
    }
}

fn plain_status(status: StatusCode) -> Response<Empty<Bytes>> {
    Response::builder()
        .status(status)
        .header(CONNECTION, HeaderValue::from_static("close"))
        .header(CACHE_CONTROL, HeaderValue::from_static("no-store"))
        .body(Empty::new())
        .expect("minimal redirect error response")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn exchange(addr: std::net::SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        String::from_utf8(buf).unwrap()
    }

    fn run_async<F: std::future::Future<Output = ()>>(future: F) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future);
    }

    #[test]
    fn port_80_listener_serves_308_405_and_400_strictly() {
        run_async(async {
            let std_listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = std_listener.local_addr().unwrap();
            spawn_redirect_listener(
                std_listener,
                RedirectListenerKind::Http80,
                org_local_ingress::LOCAL_DOMAIN.to_owned(),
                HttpLimits::default(),
            )
            .unwrap();

            let ok = exchange(
                addr,
                "GET /org/1/tasks?view=all HTTP/1.1\r\nHost: agentic-org.internal\r\n\r\n",
            )
            .await;
            assert!(
                ok.starts_with("HTTP/1.1 308 Permanent Redirect\r\n"),
                "{ok}"
            );
            assert!(
                ok.contains("location: https://agentic-org.internal/org/1/tasks?view=all\r\n"),
                "{ok}"
            );

            let post = exchange(
                addr,
                "POST /api/v1/session/sign-in HTTP/1.1\r\nHost: agentic-org.internal\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
            assert!(
                post.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"),
                "{post}"
            );
            assert!(post.contains("allow: GET, HEAD\r\n"), "{post}");

            let bad_host = exchange(addr, "GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n").await;
            assert!(
                bad_host.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "{bad_host}"
            );

            let open_redir = exchange(
                addr,
                "GET //evil.example/phish HTTP/1.1\r\nHost: agentic-org.internal\r\n\r\n",
            )
            .await;
            assert!(
                open_redir.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "{open_redir}"
            );
        });
    }

    #[test]
    fn legacy_tier1_listener_serves_302_for_exact_port_only() {
        run_async(async {
            let std_listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = std_listener.local_addr().unwrap();
            let port = addr.port();
            spawn_redirect_listener(
                std_listener,
                RedirectListenerKind::LegacyTier1 { port },
                org_local_ingress::LOCAL_DOMAIN.to_owned(),
                HttpLimits::default(),
            )
            .unwrap();

            let ok = exchange(
                addr,
                &format!("HEAD /settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
            )
            .await;
            assert!(ok.starts_with("HTTP/1.1 302 Found\r\n"), "{ok}");
            assert!(
                ok.contains("location: https://agentic-org.internal/settings\r\n"),
                "{ok}"
            );

            let wrong_host =
                exchange(addr, "GET / HTTP/1.1\r\nHost: agentic-org.internal\r\n\r\n").await;
            assert!(
                wrong_host.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "{wrong_host}"
            );
        });
    }
}
