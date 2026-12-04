use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use org_local_ingress::pki::{mint_leaf, mint_local_ca};
use org_local_ingress::provider::{CertifiedKeyPem, TlsCertProvider};
use org_local_ingress::registry::{register_route, unregister_route, HqRouteEntry};
use org_local_ingress::{LOCAL_DOMAIN, WEB_INGRESS_SOCKET_NAME};
use org_socket::local::LocalListener;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_rustls::rustls;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::TlsConnector;

use crate::{serve_router, RouterConfig, RouterListeners};

struct TestProvider {
    base_domain: String,
    chain_pem: String,
    key_pem: String,
    spki_sha256: String,
    not_after_unix: i64,
}

impl TlsCertProvider for TestProvider {
    fn base_domain(&self) -> &str {
        &self.base_domain
    }

    fn requires_local_dns(&self) -> bool {
        true
    }

    fn requires_os_ca_trust(&self) -> bool {
        true
    }

    fn load_cached(&self) -> Result<CertifiedKeyPem, String> {
        Ok(CertifiedKeyPem {
            chain_pem: self.chain_pem.clone(),
            key_pem: self.key_pem.clone().into(),
            not_after_unix: self.not_after_unix,
            spki_sha256: self.spki_sha256.clone(),
        })
    }

    fn renew_if_due(&self) -> Result<Option<CertifiedKeyPem>, String> {
        Ok(None)
    }
}

fn tls_connector_for_ca(ca_pem: &str) -> TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(ca_pem.as_bytes()) {
        roots.add(cert.unwrap()).unwrap();
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
}

async fn https_roundtrip(
    addr: SocketAddr,
    connector: &TlsConnector,
    sni: &str,
    raw_request: &str,
) -> String {
    let tcp = TcpStream::connect(addr).await.unwrap();
    let server_name = ServerName::try_from(sni.to_owned()).unwrap();
    let mut tls = connector.connect(server_name, tcp).await.unwrap();
    tls.write_all(raw_request.as_bytes()).await.unwrap();
    tls.flush().await.unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), tls.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf).into_owned()
}

async fn http_roundtrip(addr: SocketAddr, raw_request: &str) -> String {
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    tcp.write_all(raw_request.as_bytes()).await.unwrap();
    tcp.flush().await.unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), tcp.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf).into_owned()
}

fn spawn_mock_hq_unix_server(
    socket_path: &std::path::Path,
    stop: Arc<AtomicBool>,
    handle: tokio::runtime::Handle,
) -> std::thread::JoinHandle<()> {
    let listener = LocalListener::bind(socket_path).unwrap();
    let uid = org_platform::posix::effective_uid();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Acquire) {
            match listener.accept_same_uid(uid, Duration::from_millis(25), || {
                stop.load(Ordering::Acquire)
            }) {
                Ok(Some(local_stream)) => {
                    let Ok(mut stream) = handle.enter_and_convert(local_stream) else {
                        continue;
                    };
                    handle.spawn(async move {
                        let mut req_buf = [0u8; 4096];
                        let n = match tokio::time::timeout(
                            Duration::from_secs(2),
                            stream.read(&mut req_buf),
                        )
                        .await
                        {
                            Ok(Ok(n)) if n > 0 => n,
                            _ => return,
                        };
                        let req = String::from_utf8_lossy(&req_buf[..n]).into_owned();
                        let first_line = req.lines().next().unwrap_or("");
                        if first_line.starts_with("GET /sse ") {
                            let _ = stream
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\ndata: ping-1\n\n",
                                )
                                .await;
                            let _ = stream.flush().await;
                            tokio::time::sleep(Duration::from_millis(30)).await;
                            let _ = stream.write_all(b"data: ping-2\n\n").await;
                            let _ = stream.flush().await;
                        } else {
                            let lower = req.to_ascii_lowercase();
                            let has_xff = lower.contains("x-forwarded-");
                            let has_fwd = lower.contains("\r\nforwarded:");
                            let body = format!("ok;xff={has_xff};fwd={has_fwd};line={first_line}");
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                            let _ = stream.flush().await;
                        }
                    });
                }
                Ok(None) => continue,
                Err(_) => break,
            }
        }
    })
}

trait EnterConvert {
    fn enter_and_convert(
        &self,
        stream: org_socket::local::LocalStream,
    ) -> std::io::Result<tokio::net::UnixStream>;
}

impl EnterConvert for tokio::runtime::Handle {
    fn enter_and_convert(
        &self,
        stream: org_socket::local::LocalStream,
    ) -> std::io::Result<tokio::net::UnixStream> {
        let _guard = self.enter();
        stream.into_tokio()
    }
}

#[test]
fn shared_router_end_to_end_tls_proxy_switcher_sse_redirect_and_dns() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("local-ingress");
        org_platform::fs::create_owner_only_dir_all(&state_dir).unwrap();
        let uid = org_platform::posix::effective_uid();

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let ca = mint_local_ca(now).unwrap();
        let leaf = mint_leaf(&ca.cert_pem, &ca.key_pem, now).unwrap();
        let connector = tls_connector_for_ca(&ca.cert_pem);

        let https_std = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let https_addr = https_std.local_addr().unwrap();
        let http_std = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let http_addr = http_std.local_addr().unwrap();
        let dns_std = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let dns_addr = dns_std.local_addr().unwrap();

        let provider = Arc::new(TestProvider {
            base_domain: LOCAL_DOMAIN.to_owned(),
            chain_pem: leaf.checked.chain().to_owned(),
            key_pem: leaf.checked.key().to_owned(),
            spki_sha256: "test-spki".to_owned(),
            not_after_unix: leaf.checked.not_after(),
        });
        let mut cfg = RouterConfig::new(state_dir.clone(), uid);
        cfg.loopback_ip = Ipv4Addr::new(127, 0, 0, 2);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let router_task = tokio::spawn(serve_router(
            RouterListeners {
                https: https_std,
                http: http_std,
                dns: Some(dns_std),
            },
            cfg,
            provider,
            async move {
                let _ = shutdown_rx.await;
            },
        ));

        tokio::time::sleep(Duration::from_millis(50)).await;

        // 1. Port :80 redirects apex and valid single-label HQ subdomains with 308, rejects invalid host.
        let r80 = http_roundtrip(
            http_addr,
            "GET /inbox?a=1 HTTP/1.1\r\nHost: app.agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(r80.starts_with("HTTP/1.1 308"), "got: {r80}");
        assert!(r80.contains("location: https://app.agentic-org.internal/inbox?a=1"));

        let r80_bad = http_roundtrip(
            http_addr,
            "GET / HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(r80_bad.starts_with("HTTP/1.1 400"), "got: {r80_bad}");

        // 2. SNI vs Host mismatch rejected with 400.
        let mismatch = https_roundtrip(
            https_addr,
            &connector,
            "app.agentic-org.internal",
            "GET / HTTP/1.1\r\nHost: lab.agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(mismatch.starts_with("HTTP/1.1 400"), "got: {mismatch}");

        // 3. Apex with 0 registered HQs -> 200 empty-state switcher with strict CSP.
        let apex0 = https_roundtrip(
            https_addr,
            &connector,
            "agentic-org.internal",
            "GET / HTTP/1.1\r\nHost: agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(apex0.starts_with("HTTP/1.1 200"), "got: {apex0}");
        assert!(apex0.contains("No HQs are currently registered"));
        assert!(apex0.contains("content-security-policy: default-src 'none'"));

        // 4. Register 1 running HQ (`app`) -> apex `/` redirects 302, `/__hqs` renders switcher,
        //    direct subdomain proxies cleanly & strips X-Forwarded-*, and SSE streams live.
        let default_run = tmp.path().join("hq-app-run");
        org_platform::fs::create_owner_only_dir_all(&default_run).unwrap();
        let default_sock = default_run.join(WEB_INGRESS_SOCKET_NAME);
        let stop_hq = Arc::new(AtomicBool::new(false));
        let hq_handle = spawn_mock_hq_unix_server(
            &default_sock,
            Arc::clone(&stop_hq),
            tokio::runtime::Handle::current(),
        );

        register_route(
            &state_dir,
            &HqRouteEntry {
                instance_id: "inst_default".to_owned(),
                instance_name: "app".to_owned(),
                upstream_socket: default_sock.clone(),
                legacy_http_url: None,
            },
            uid,
        )
        .unwrap();

        let apex1 = https_roundtrip(
            https_addr,
            &connector,
            "agentic-org.internal",
            "GET /tasks?view=mine HTTP/1.1\r\nHost: agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(apex1.starts_with("HTTP/1.1 302"), "got: {apex1}");
        assert!(apex1.contains("location: https://app.agentic-org.internal/tasks?view=mine"));

        let force_sw = https_roundtrip(
            https_addr,
            &connector,
            "agentic-org.internal",
            "GET /__hqs HTTP/1.1\r\nHost: agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(force_sw.starts_with("HTTP/1.1 200"), "got: {force_sw}");
        assert!(force_sw.contains("https://app.agentic-org.internal/"));
        assert!(force_sw.contains("Running"));

        let proxied = https_roundtrip(
            https_addr,
            &connector,
            "app.agentic-org.internal",
            "GET /hello HTTP/1.1\r\nHost: app.agentic-org.internal\r\nX-Forwarded-For: 1.2.3.4\r\nForwarded: for=1.2.3.4\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(proxied.starts_with("HTTP/1.1 200"), "got: {proxied}");
        assert!(
            proxied.contains("ok;xff=false;fwd=false;line=GET /hello HTTP/1.1"),
            "got: {proxied}"
        );

        let sse = https_roundtrip(
            https_addr,
            &connector,
            "app.agentic-org.internal",
            "GET /sse HTTP/1.1\r\nHost: app.agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(sse.starts_with("HTTP/1.1 200"), "got: {sse}");
        assert!(sse.contains("data: ping-1") && sse.contains("data: ping-2"));

        // 5. Register 2nd stopped HQ (`lab`) -> apex `/` now renders Switcher showing app Running
        //    and lab Stopped; direct `lab` returns calm 503; unknown `ghost` returns 404.
        let lab_run = tmp.path().join("hq-lab-run");
        org_platform::fs::create_owner_only_dir_all(&lab_run).unwrap();
        register_route(
            &state_dir,
            &HqRouteEntry {
                instance_id: "inst_lab".to_owned(),
                instance_name: "lab".to_owned(),
                upstream_socket: lab_run.join(WEB_INGRESS_SOCKET_NAME),
                legacy_http_url: None,
            },
            uid,
        )
        .unwrap();

        let apex2 = https_roundtrip(
            https_addr,
            &connector,
            "agentic-org.internal",
            "GET / HTTP/1.1\r\nHost: agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(apex2.starts_with("HTTP/1.1 200"), "got: {apex2}");
        assert!(apex2.contains("app.agentic-org.internal"));
        assert!(apex2.contains("lab.agentic-org.internal"));
        assert!(apex2.contains("Running"));
        assert!(apex2.contains("Stopped"));

        let stopped = https_roundtrip(
            https_addr,
            &connector,
            "lab.agentic-org.internal",
            "GET / HTTP/1.1\r\nHost: lab.agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(stopped.starts_with("HTTP/1.1 503"), "got: {stopped}");
        assert!(stopped.contains("agentic-org start --name lab"));

        let unknown = https_roundtrip(
            https_addr,
            &connector,
            "ghost.agentic-org.internal",
            "GET / HTTP/1.1\r\nHost: ghost.agentic-org.internal\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(unknown.starts_with("HTTP/1.1 404"), "got: {unknown}");

        // 6. Embedded DNS socket answers `app.agentic-org.internal` with 127.0.0.2.
        let client_udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        client_udp
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut query = vec![
            0x12, 0x34, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        for label in ["app", "agentic-org", "internal"] {
            query.push(label.len() as u8);
            query.extend_from_slice(label.as_bytes());
        }
        query.extend_from_slice(&[0x00, 0x00, 0x01, 0x00, 0x01]);
        client_udp.send_to(&query, dns_addr).unwrap();
        let mut dns_resp = [0u8; 512];
        let n = client_udp.recv(&mut dns_resp).unwrap();
        assert!(n >= 16);
        assert_eq!(&dns_resp[n - 4..n], &[127, 0, 0, 2]);

        unregister_route(&state_dir, "default").unwrap();
        unregister_route(&state_dir, "lab").unwrap();
        stop_hq.store(true, Ordering::Release);
        let _ = hq_handle.join();
        let _ = shutdown_tx.send(());
        router_task.await.unwrap().unwrap();
    });
}
