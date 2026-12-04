//! Port `:80` HTTP-to-HTTPS permanent (`308`) redirect server for the machine router.

use std::convert::Infallible;
use std::future::{poll_fn, Future};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;

use hyper::body::Incoming;
use hyper::header::{self, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use org_local_ingress::redirect_policy::{
    decide_redirect_for_domain, RedirectDecision, RedirectListenerKind,
};
use tokio::net::TcpListener;
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use crate::switcher::{plain_status_response, redirect_response, RouterBody};
use crate::RouterLimits;

pub(crate) async fn serve_http_redirect(
    listener: TcpListener,
    base_domain: Arc<String>,
    limits: RouterLimits,
    mut shutdown: watch::Receiver<bool>,
) {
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
        let domain = Arc::clone(&base_domain);

        tasks.spawn(async move {
            let _permit = permit;
            let io = TokioIo::new(stream);
            let mut builder = http1::Builder::new();
            builder
                .timer(TokioTimer::new())
                .header_read_timeout(limits.header_timeout)
                .max_buf_size(limits.header_bytes)
                .max_headers(limits.header_count)
                .keep_alive(false);

            let svc = service_fn(move |req: Request<Incoming>| {
                let domain = Arc::clone(&domain);
                async move { Ok::<Response<RouterBody>, Infallible>(handle_redirect(req, &domain)) }
            });
            let _ = builder.serve_connection(io, svc).await;
        });
    }

    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

fn handle_redirect(req: Request<Incoming>, base_domain: &str) -> Response<RouterBody> {
    let mut hosts = Vec::new();
    for value in req.headers().get_all(header::HOST) {
        let Ok(host) = value.to_str() else {
            return plain_status_response(StatusCode::BAD_REQUEST, "bad request\n");
        };
        hosts.push(host);
    }
    let method = req.method().as_str();
    let target = req.uri().to_string();

    match decide_redirect_for_domain(
        method,
        &target,
        &hosts,
        RedirectListenerKind::Http80,
        base_domain,
    ) {
        RedirectDecision::Redirect { status, location } => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::PERMANENT_REDIRECT);
            redirect_response(code, &location)
        }
        RedirectDecision::MethodNotAllowed => {
            let mut resp =
                plain_status_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed\n");
            resp.headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            resp
        }
        RedirectDecision::BadRequest => {
            plain_status_response(StatusCode::BAD_REQUEST, "bad request\n")
        }
    }
}
