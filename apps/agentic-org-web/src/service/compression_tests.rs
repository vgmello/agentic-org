use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use crate::assets::BuildFiles;
use crate::body::BusinessBody;
use crate::path::RequestPath;
use crate::service::{
    run_web, ApiBackend, ApiLimits, ApiReply, AsyncDispatch, PreparedCall, WebConfig, WebReply,
};
use crate::sse::WebBody;
use crate::transport::{HttpLimits, ListenMode};
use crate::Hsts;
use flate2::read::GzDecoder;
use hyper::body::Bytes;
use hyper::header::{HeaderValue, CACHE_CONTROL, CONTENT_TYPE, SET_COOKIE};
use hyper::http::request::Parts;
use hyper::{Method, Response, StatusCode};
use org_host_control::listen::ListenOrigin;
use org_proto::web::WebErrorCode;
use serde_json::{json, Value};
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

const GUARD: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
enum Route {
    LargeJson,
    SmallJson,
    SetCookieJson,
    SseStream,
}

struct Backend {
    sse_release: Arc<tokio::sync::Notify>,
}

impl ApiBackend for Backend {
    type Route = Route;
    type Call = Route;

    fn route(&self, request: &Parts, path: &RequestPath) -> Result<Route, ApiReply> {
        match (
            request.method.clone(),
            path.segments()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice(),
        ) {
            (Method::GET | Method::HEAD, ["api", "v1", "large"]) => Ok(Route::LargeJson),
            (Method::GET, ["api", "v1", "small"]) => Ok(Route::SmallJson),
            (Method::GET, ["api", "v1", "cookie"]) => Ok(Route::SetCookieJson),
            (Method::GET, ["api", "v1", "events", "stream"]) => Ok(Route::SseStream),
            _ => Err(ApiReply::error(
                StatusCode::NOT_FOUND,
                WebErrorCode::NotFound,
                "Not found.",
            )),
        }
    }

    fn prepare(&self, route: Route, _: BusinessBody) -> Result<PreparedCall<Route>, ApiReply> {
        Ok(PreparedCall::read(route, 0))
    }

    fn dispatch_async(self: Arc<Self>, call: Route) -> AsyncDispatch<Route> {
        if !matches!(call, Route::SseStream) {
            return AsyncDispatch::Sync(call);
        }
        let release = Arc::clone(&self.sse_release);
        AsyncDispatch::Async {
            streaming: true,
            future: Box::pin(async move {
                let (tx, rx) = tokio_mpsc::channel(4);
                tokio::spawn(async move {
                    let frame1 = format!("event: ping\ndata: {}\n\n", "a".repeat(1500));
                    let _ = tx.send(Bytes::from(frame1)).await;
                    release.notified().await;
                    let _ = tx
                        .send(Bytes::from_static(b"event: done\ndata: ok\n\n"))
                        .await;
                });
                let response = Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, "text/event-stream")
                    .header(CACHE_CONTROL, "no-store")
                    .body(WebBody::channel(rx))
                    .expect("valid sse response");
                WebReply::Stream(response)
            }),
        }
    }

    fn execute(&self, call: Route) -> ApiReply {
        match call {
            Route::LargeJson => ApiReply::json(StatusCode::OK, large_payload()),
            Route::SmallJson => ApiReply::json(StatusCode::OK, json!({"ok": true})),
            Route::SetCookieJson => ApiReply::json(StatusCode::OK, large_payload())
                .with_header(SET_COOKIE, HeaderValue::from_static("sid=opaque; HttpOnly")),
            Route::SseStream => unreachable!("handled in dispatch_async"),
        }
    }
}

fn large_payload() -> Value {
    let items: Vec<Value> = (0..40)
        .map(|i| {
            json!({
                "id": format!("T-A{i:03}"),
                "title": "Compressed task payload item for HTTP response negotiation verification",
                "status": "in_progress"
            })
        })
        .collect();
    json!({ "result": { "items": items } })
}

struct Server {
    address: SocketAddr,
    sse_release: Arc<tokio::sync::Notify>,
    stop: Option<oneshot::Sender<()>>,
    done: mpsc::Receiver<std::io::Result<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let origin = ListenOrigin::parse(&format!("http://{address}")).unwrap();
        let large_js = format!(
            "export const data = {:?};\n",
            "hello-agentic-org-".repeat(120)
        );
        let large_html = format!(
            "<!doctype html><html><body>{}<script>0</script></body></html>",
            "<p>agentic-org-ui</p>".repeat(100)
        );
        let large_png = vec![0x89u8; 4096];
        let files = BuildFiles::from_files([
            ("index.html".into(), large_html.into_bytes()),
            (
                "_app/immutable/chunks/app.a1b2C3d4.js".into(),
                large_js.into_bytes(),
            ),
            ("logo.png".into(), large_png),
        ])
        .unwrap();
        let sse_release = Arc::new(tokio::sync::Notify::new());
        let backend = Backend {
            sse_release: Arc::clone(&sse_release),
        };
        let (stop, stopped) = oneshot::channel();
        let (ready, initialized) = mpsc::channel();
        let (done, completed) = mpsc::channel();
        let thread = thread::spawn(move || {
            let result = run_web(
                listener,
                WebConfig {
                    mode: ListenMode::HttpLoopback,
                    origin,
                    hsts: Hsts::Off,
                    http: HttpLimits::default(),
                    api: ApiLimits::default(),
                },
                files,
                move || {
                    ready.send(()).unwrap();
                    Ok((backend, async {
                        let _ = stopped.await;
                    }))
                },
            );
            let _ = done.send(result);
        });
        initialized.recv_timeout(GUARD).unwrap();
        Self {
            address,
            sse_release,
            stop: Some(stop),
            done: completed,
            thread: Some(thread),
        }
    }

    fn exchange(&self, method: &str, path: &str, extra_headers: &[(&str, &str)]) -> RawReply {
        let mut stream = TcpStream::connect(self.address).unwrap();
        stream.set_read_timeout(Some(GUARD)).unwrap();
        stream.set_write_timeout(Some(GUARD)).unwrap();
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            self.address
        );
        for (name, value) in extra_headers {
            req.push_str(&format!("{name}: {value}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        parse_raw_reply(&bytes)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.sse_release.notify_waiters();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let result = self.done.recv_timeout(GUARD).expect("gateway did not stop");
        self.thread.take().unwrap().join().unwrap();
        result.unwrap();
    }
}

struct RawReply {
    status: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn parse_raw_reply(raw: &[u8]) -> RawReply {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator");
    let head = std::str::from_utf8(&raw[..split]).expect("UTF-8 headers");
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().to_owned();
    let mut headers = BTreeMap::new();
    for line in lines {
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    RawReply {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut decoder = GzDecoder::new(bytes);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).unwrap();
    out
}

#[test]
fn json_api_compresses_above_threshold_and_respects_vary_head_and_set_cookie() {
    let server = Server::start();

    let gz = server.exchange("GET", "/api/v1/large", &[("Accept-Encoding", "br, gzip")]);
    assert_eq!(gz.status, "HTTP/1.1 200 OK");
    assert_eq!(
        gz.headers.get("content-encoding").map(String::as_str),
        Some("gzip")
    );
    assert_eq!(
        gz.headers.get("vary").map(String::as_str),
        Some("Accept-Encoding")
    );
    let expected = serde_json::to_vec(&large_payload()).unwrap();
    assert!(gz.body.len() < expected.len());
    assert_eq!(
        gz.headers["content-length"].parse::<usize>().unwrap(),
        gz.body.len()
    );
    assert_eq!(gunzip(&gz.body), expected);

    let head = server.exchange("HEAD", "/api/v1/large", &[("Accept-Encoding", "gzip")]);
    assert_eq!(head.status, "HTTP/1.1 200 OK");
    assert_eq!(
        head.headers.get("content-encoding").map(String::as_str),
        Some("gzip")
    );
    assert_eq!(
        head.headers.get("vary").map(String::as_str),
        Some("Accept-Encoding")
    );
    assert_eq!(
        head.headers["content-length"].parse::<usize>().unwrap(),
        gz.body.len()
    );
    assert!(head.body.is_empty());

    let plain = server.exchange("GET", "/api/v1/large", &[]);
    assert_eq!(plain.status, "HTTP/1.1 200 OK");
    assert!(!plain.headers.contains_key("content-encoding"));
    assert_eq!(
        plain.headers.get("vary").map(String::as_str),
        Some("Accept-Encoding")
    );
    assert_eq!(plain.body, expected);

    let refused = server.exchange("GET", "/api/v1/large", &[("Accept-Encoding", "gzip;q=0")]);
    assert_eq!(refused.status, "HTTP/1.1 200 OK");
    assert!(!refused.headers.contains_key("content-encoding"));
    assert_eq!(refused.body, expected);

    let small = server.exchange("GET", "/api/v1/small", &[("Accept-Encoding", "gzip")]);
    assert_eq!(small.status, "HTTP/1.1 200 OK");
    assert!(!small.headers.contains_key("content-encoding"));
    assert!(!small.headers.contains_key("vary"));

    let cookie = server.exchange("GET", "/api/v1/cookie", &[("Accept-Encoding", "gzip")]);
    assert_eq!(cookie.status, "HTTP/1.1 200 OK");
    assert!(!cookie.headers.contains_key("content-encoding"));
    assert_eq!(cookie.body, expected);
}

#[test]
fn static_assets_negotiate_gzip_with_distinct_etags_and_skip_binaries() {
    let server = Server::start();
    let js_path = "/_app/immutable/chunks/app.a1b2C3d4.js";

    let gz = server.exchange("GET", js_path, &[("Accept-Encoding", "gzip")]);
    assert_eq!(gz.status, "HTTP/1.1 200 OK");
    assert_eq!(
        gz.headers.get("content-encoding").map(String::as_str),
        Some("gzip")
    );
    assert_eq!(
        gz.headers.get("vary").map(String::as_str),
        Some("Accept-Encoding")
    );
    let gz_etag = gz.headers["etag"].clone();
    assert!(gz_etag.ends_with("-gzip\""));

    let plain = server.exchange("GET", js_path, &[]);
    assert_eq!(plain.status, "HTTP/1.1 200 OK");
    assert!(!plain.headers.contains_key("content-encoding"));
    assert_eq!(
        plain.headers.get("vary").map(String::as_str),
        Some("Accept-Encoding")
    );
    let plain_etag = plain.headers["etag"].clone();
    assert_ne!(gz_etag, plain_etag);
    assert_eq!(gunzip(&gz.body), plain.body);

    let not_mod = server.exchange(
        "GET",
        js_path,
        &[("Accept-Encoding", "gzip"), ("If-None-Match", &gz_etag)],
    );
    assert_eq!(not_mod.status, "HTTP/1.1 304 Not Modified");
    assert_eq!(not_mod.headers["etag"], gz_etag);
    assert!(not_mod.body.is_empty());

    let mismatch = server.exchange(
        "GET",
        js_path,
        &[("Accept-Encoding", "gzip"), ("If-None-Match", &plain_etag)],
    );
    assert_eq!(mismatch.status, "HTTP/1.1 200 OK");

    let html = server.exchange("GET", "/", &[("Accept-Encoding", "gzip")]);
    assert_eq!(html.status, "HTTP/1.1 200 OK");
    assert_eq!(
        html.headers.get("content-encoding").map(String::as_str),
        Some("gzip")
    );
    assert_eq!(
        html.headers.get("vary").map(String::as_str),
        Some("Accept-Encoding")
    );
    assert!(std::str::from_utf8(&gunzip(&html.body))
        .unwrap()
        .contains("agentic-org-ui"));

    let png = server.exchange("GET", "/logo.png", &[("Accept-Encoding", "gzip")]);
    assert_eq!(png.status, "HTTP/1.1 200 OK");
    assert!(!png.headers.contains_key("content-encoding"));
    assert!(!png.headers.contains_key("vary"));
    assert_eq!(png.body, vec![0x89u8; 4096]);
}

#[test]
fn sse_stream_stays_uncompressed_and_unbuffered() {
    let server = Server::start();
    let mut stream = TcpStream::connect(server.address).unwrap();
    stream.set_read_timeout(Some(GUARD)).unwrap();
    stream.set_write_timeout(Some(GUARD)).unwrap();
    let req = format!(
        "GET /api/v1/events/stream HTTP/1.1\r\nHost: {}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n",
        server.address
    );
    stream.write_all(req.as_bytes()).unwrap();

    // First frame must arrive immediately while the stream is still open (unbuffered, uncompressed).
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !String::from_utf8_lossy(&buf).contains("event: ping\ndata: ")
        || !String::from_utf8_lossy(&buf).contains("\n\n")
    {
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "SSE closed before first frame");
        buf.extend_from_slice(&chunk[..n]);
    }
    let received = String::from_utf8_lossy(&buf);
    let head = received
        .split("\r\n\r\n")
        .next()
        .unwrap()
        .to_ascii_lowercase();
    assert!(head.contains("content-type: text/event-stream"), "{head}");
    assert!(
        !head.contains("content-encoding"),
        "SSE must never be compressed: {head}"
    );

    // Release the second frame and verify clean stream completion.
    server.sse_release.notify_one();
    stream.read_to_end(&mut buf).unwrap();
    let full = String::from_utf8_lossy(&buf);
    assert!(full.contains("event: done\ndata: ok\n\n"), "{full}");
}
