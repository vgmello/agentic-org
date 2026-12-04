//! HTTPS `:443` TLS terminator, SNI/Host router, and unbuffered HTTP/1.1 + SSE + WebSocket
//! reverse proxy to per-HQ `0600` Unix domain sockets (`ADR-0047` §2.4).

use std::convert::Infallible;
use std::future::{poll_fn, Future};
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::header::{self, HeaderName, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use org_local_ingress::registry::load_route;
use org_local_ingress::validate_instance_slug;
use tokio::net::TcpListener;
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;
use tokio::time;
use tokio_rustls::TlsAcceptor;

use crate::switcher::{
    handle_apex_request, plain_status_response, stopped_hq_response, unknown_hq_response,
    ProbeCache, RouterBody,
};
use crate::tls::RouterTls;
use crate::RouterLimits;

const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct ProxyContext {
    pub(crate) state_dir: PathBuf,
    pub(crate) expected_uid: u32,
    pub(crate) base_domain: String,
    pub(crate) probes: Arc<ProbeCache>,
}

pub(crate) async fn serve_https_proxy(
    listener: TcpListener,
    tls: Arc<RouterTls>,
    ctx: Arc<ProxyContext>,
    limits: RouterLimits,
    mut shutdown: watch::Receiver<bool>,
) {
    let acceptor = TlsAcceptor::from(tls.server_config());
    let permits = Arc::new(Semaphore::new(limits.connections));
    let mut tasks = JoinSet::new();

    loop {
        while tasks.try_join_next().is_some() {}

        let accepted = {
            let mut accept_fut = pin!(listener.accept());
            let mut shutdown_fut = pin!(shutdown.changed());
            poll_fn(|cx| {
                if shutdown_fut.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                match accept_fut.as_mut().poll(cx) {
                    Poll::Ready(res) => Poll::Ready(Some(res)),
                    Poll::Pending => Poll::Pending,
                }
            })
            .await
        };
        let Some(accepted) = accepted else {
            break;
        };

        let Ok((stream, _peer)) = accepted else {
            continue;
        };
        let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let _ = stream.set_nodelay(true);
        let acceptor = acceptor.clone();
        let ctx = Arc::clone(&ctx);

        tasks.spawn(async move {
            let _permit = permit;
            let tls_stream =
                match time::timeout(limits.handshake_timeout, acceptor.accept(stream)).await {
                    Ok(Ok(s)) => s,
                    Ok(Err(err)) => {
                        tracing::debug!(error = %err, "local-router TLS handshake failed");
                        return;
                    }
                    Err(_) => {
                        tracing::debug!("local-router TLS handshake timed out");
                        return;
                    }
                };

            let sni: Option<Arc<str>> = tls_stream
                .get_ref()
                .1
                .server_name()
                .map(|s| Arc::<str>::from(s.to_ascii_lowercase()));

            let io = TokioIo::new(tls_stream);
            let mut builder = http1::Builder::new();
            builder
                .timer(TokioTimer::new())
                .header_read_timeout(limits.header_timeout)
                .max_buf_size(limits.header_bytes)
                .max_headers(limits.header_count);

            let svc = service_fn(move |req: Request<Incoming>| {
                let ctx = Arc::clone(&ctx);
                let sni = sni.clone();
                async move {
                    Ok::<Response<RouterBody>, Infallible>(
                        route_https_request(req, sni.as_deref(), &ctx).await,
                    )
                }
            });

            let _ = builder.serve_connection(io, svc).with_upgrades().await;
        });
    }

    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

enum HostTarget<'a> {
    Apex,
    Subdomain(&'a str),
}

async fn route_https_request(
    req: Request<Incoming>,
    sni: Option<&str>,
    ctx: &ProxyContext,
) -> Response<RouterBody> {
    if req.method() == Method::CONNECT {
        return plain_status_response(StatusCode::BAD_REQUEST, "CONNECT is not supported\n");
    }
    if !is_safe_origin_form_uri(req.uri()) {
        return plain_status_response(StatusCode::BAD_REQUEST, "invalid request target\n");
    }
    let Some(host) = extract_single_https_host(req.headers()) else {
        return plain_status_response(StatusCode::BAD_REQUEST, "missing or invalid Host header\n");
    };
    let Some(sni_host) = sni else {
        return plain_status_response(StatusCode::BAD_REQUEST, "TLS SNI is required\n");
    };
    if host != sni_host {
        return plain_status_response(
            StatusCode::BAD_REQUEST,
            "Host header does not match TLS SNI\n",
        );
    }

    let base = ctx.base_domain.to_ascii_lowercase();
    let target = match classify_host(&host, &base) {
        Some(t) => t,
        None => {
            return plain_status_response(StatusCode::BAD_REQUEST, "unknown host\n");
        }
    };

    match target {
        HostTarget::Apex => {
            let path_and_query = req.uri().path_and_query().map_or("/", |pq| pq.as_str());
            handle_apex_request(
                req.method(),
                path_and_query,
                &ctx.state_dir,
                ctx.expected_uid,
                &base,
                &ctx.probes,
            )
            .await
        }
        HostTarget::Subdomain(slug) => proxy_to_hq(req, slug, &host, &base, ctx).await,
    }
}

async fn proxy_to_hq(
    mut req: Request<Incoming>,
    slug: &str,
    canonical_host: &str,
    base_domain: &str,
    ctx: &ProxyContext,
) -> Response<RouterBody> {
    let head_only = req.method() == Method::HEAD;

    let route = match load_route(&ctx.state_dir, slug, ctx.expected_uid) {
        Ok(Some(route)) => route,
        Ok(None) => return unknown_hq_response(slug, base_domain, head_only),
        Err(err) => {
            tracing::warn!(slug = %slug, error = %err, "refused unsafe route entry");
            return plain_status_response(StatusCode::BAD_GATEWAY, "unsafe route configuration\n");
        }
    };

    let upstream_path = route.upstream_socket.clone();
    let expected_uid = ctx.expected_uid;
    let stream = match time::timeout(
        UPSTREAM_CONNECT_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            org_socket::local::connect_same_uid_async(&upstream_path, expected_uid)
        }),
    )
    .await
    {
        Ok(Ok(Ok(stream))) => stream,
        Ok(Ok(Err(_))) | Ok(Err(_)) | Err(_) => {
            return stopped_hq_response(slug, base_domain, head_only);
        }
    };

    let wants_upgrade = req.headers().contains_key(header::UPGRADE);
    let client_upgrade = wants_upgrade.then(|| hyper::upgrade::on(&mut req));

    sanitize_upstream_headers(req.headers_mut(), canonical_host);

    let io = TokioIo::new(stream);
    let (mut sender, conn) = match hyper::client::conn::http1::Builder::new()
        .handshake(io)
        .await
    {
        Ok(pair) => pair,
        Err(err) => {
            tracing::debug!(slug = %slug, error = %err, "upstream http1 handshake failed");
            return stopped_hq_response(slug, base_domain, head_only);
        }
    };

    if wants_upgrade {
        tokio::spawn(async move {
            let _ = conn.with_upgrades().await;
        });
    } else {
        tokio::spawn(async move {
            let _ = conn.await;
        });
    }

    let mut upstream_resp = match sender.send_request(req).await {
        Ok(resp) => resp,
        Err(err) => {
            tracing::debug!(slug = %slug, error = %err, "upstream request failed");
            return stopped_hq_response(slug, base_domain, head_only);
        }
    };

    if upstream_resp.status() == StatusCode::SWITCHING_PROTOCOLS {
        if let Some(client_upg_fut) = client_upgrade {
            let server_upg_fut = hyper::upgrade::on(&mut upstream_resp);
            tokio::spawn(async move {
                let server_task = tokio::spawn(server_upg_fut);
                let Ok(client) = client_upg_fut.await else {
                    return;
                };
                let Ok(Ok(server)) = server_task.await else {
                    return;
                };
                let mut client_io = TokioIo::new(client);
                let mut server_io = TokioIo::new(server);
                let _ = tokio::io::copy_bidirectional(&mut client_io, &mut server_io).await;
            });
        }
    }

    // Stream upstream response body directly without buffering (preserves SSE & large responses).
    upstream_resp.map(|body| body.boxed())
}

fn sanitize_upstream_headers(headers: &mut hyper::HeaderMap, canonical_host: &str) {
    let to_strip: Vec<HeaderName> = headers
        .keys()
        .filter(|name| {
            let s = name.as_str();
            s.starts_with("x-forwarded-") || s == "forwarded"
        })
        .cloned()
        .collect();
    for name in to_strip {
        headers.remove(name);
    }
    if let Ok(val) = HeaderValue::from_str(canonical_host) {
        headers.insert(header::HOST, val);
    }
}

fn extract_single_https_host(headers: &hyper::HeaderMap) -> Option<String> {
    let mut iter = headers.get_all(header::HOST).iter();
    let first = iter.next()?.to_str().ok()?;
    if iter.next().is_some() || first.is_empty() {
        return None;
    }
    if first.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return None;
    }
    let bare = first.strip_suffix(":443").unwrap_or(first);
    if bare.contains(':') {
        return None;
    }
    Some(bare.to_ascii_lowercase())
}

fn classify_host<'a>(host: &'a str, base_domain: &str) -> Option<HostTarget<'a>> {
    if host == base_domain {
        return Some(HostTarget::Apex);
    }
    let suffix_len = base_domain.len() + 1;
    if host.len() <= suffix_len || !host.ends_with(base_domain) {
        return None;
    }
    let dot_idx = host.len() - suffix_len;
    if host.as_bytes()[dot_idx] != b'.' {
        return None;
    }
    let slug = &host[..dot_idx];
    validate_instance_slug(slug).ok()?;
    Some(HostTarget::Subdomain(slug))
}

fn is_safe_origin_form_uri(uri: &hyper::Uri) -> bool {
    if uri.scheme().is_some() || uri.authority().is_some() {
        return false;
    }
    let raw = uri.to_string();
    if !raw.starts_with('/') || raw.starts_with("//") || raw.starts_with("/\\") {
        return false;
    }
    !raw.bytes().any(|b| b <= 0x20 || b == 0x7f)
}
