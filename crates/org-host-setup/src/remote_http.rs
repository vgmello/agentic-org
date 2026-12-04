//! Direct, pinned HTTPS requests originating from the human CLI. No redirects or proxies.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN};
use hyper::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use org_host_control::listen::{ListenOrigin, OriginHost, OriginScheme};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use zeroize::Zeroizing;

use super::{
    remote_session::{self, RemoteSession},
    remote_tls,
};

const DEADLINE: Duration = Duration::from_secs(15);
const MAX_RESPONSE: usize = 32 * 1024 * 1024;

pub struct RemoteClient {
    origin: ListenOrigin,
    pin: Option<[u8; 32]>,
    runtime: tokio::runtime::Runtime,
}

struct SensitiveBody(Zeroizing<Vec<u8>>);
impl AsRef<[u8]> for SensitiveBody {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl RemoteClient {
    pub fn new(server: &str, pin: Option<&str>) -> Result<Self, String> {
        let origin = ListenOrigin::parse(server)
            .map_err(|_| "Server must be a canonical HTTP(S) origin".to_owned())?;
        let pin = pin
            .map(remote_session::parse_pin)
            .transpose()
            .map_err(str::to_owned)?;
        match (origin.scheme(), pin) {
            (OriginScheme::Https, None) => {
                return Err("HTTPS requires an explicit SHA-256 TLS pin".into())
            }
            (OriginScheme::Http, Some(_)) => {
                return Err("A TLS pin is valid only with HTTPS".into())
            }
            (OriginScheme::Http, None)
                if !matches!(
                    origin.host().to_string().as_str(),
                    "127.0.0.1" | "[::1]" | "localhost"
                ) =>
            {
                return Err("Plain HTTP is refused for non-loopback hosts".into())
            }
            _ => (),
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Cannot create remote HTTP runtime".to_owned())?;
        Ok(Self {
            origin,
            pin,
            runtime,
        })
    }

    pub fn origin(&self) -> &str {
        self.origin.as_str()
    }
    pub fn canonical_pin(&self) -> Option<String> {
        self.pin.as_ref().map(remote_session::canonical_pin)
    }

    async fn connect(&self) -> Result<TcpStream, String> {
        let port = self.origin.port();
        let connected = match self.origin.host() {
            OriginHost::Domain(host)
                if self.origin.scheme() == OriginScheme::Http && host == "localhost" =>
            {
                TcpStream::connect(
                    &[
                        SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
                        SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port),
                    ][..],
                )
                .await
            }
            OriginHost::Domain(host) => TcpStream::connect((host.as_str(), port)).await,
            OriginHost::Ipv4(address) => TcpStream::connect((IpAddr::V4(*address), port)).await,
            OriginHost::Ipv6(address) => TcpStream::connect((IpAddr::V6(*address), port)).await,
        }
        .map_err(|_| "Cannot connect to server".to_owned())?;
        Ok(connected)
    }

    pub fn request(
        &self,
        method: Method,
        path: &'static str,
        body: Zeroizing<Vec<u8>>,
        session: Option<&RemoteSession>,
    ) -> Result<Response<Incoming>, String> {
        let authority = self.origin().split_once("://").expect("parsed origin").1;
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, authority)
            .header(ORIGIN, self.origin())
            .header(CONTENT_TYPE, "application/json");
        if let Some(session) = session {
            if session.server != self.origin() || session.tls_pin != self.canonical_pin() {
                return Err("Saved session does not match the server or TLS pin".into());
            }
            let cookie_text =
                Zeroizing::new(format!("{}={}", session.cookie_name, session.cookie_value));
            let mut cookie = hyper::header::HeaderValue::from_str(&cookie_text)
                .map_err(|_| "Invalid saved session cookie".to_owned())?;
            let mut proof = hyper::header::HeaderValue::from_str(&session.proof)
                .map_err(|_| "Invalid saved session proof".to_owned())?;
            cookie.set_sensitive(true);
            proof.set_sensitive(true);
            builder = builder
                .header(COOKIE, cookie)
                .header("X-Org-Session-Proof", proof);
        }
        let request = builder
            .body(Full::new(Bytes::from_owner(SensitiveBody(body))))
            .map_err(|_| "Invalid HTTP request".to_owned())?;
        self.runtime.block_on(async {
            tokio::time::timeout(DEADLINE, async {
                let stream = self.connect().await?;
                let response = if let Some(pin) = self.pin {
                    let cfg = remote_tls::pinned_client_config(pin)
                        .map_err(|_| "TLS configuration failed".to_owned())?;
                    let name = match self.origin.host() {
                        OriginHost::Domain(name) => ServerName::try_from(name.clone())
                            .map_err(|_| "Invalid TLS server name".to_owned())?,
                        OriginHost::Ipv4(addr) => ServerName::IpAddress(IpAddr::V4(*addr).into()),
                        OriginHost::Ipv6(addr) => ServerName::IpAddress(IpAddr::V6(*addr).into()),
                    };
                    let stream = TlsConnector::from(Arc::new(cfg))
                        .connect(name, stream)
                        .await
                        .map_err(|_| {
                            "TLS handshake failed (check the certificate pin)".to_owned()
                        })?;
                    send(stream, request).await?
                } else {
                    send(stream, request).await?
                };
                if response.status().is_redirection() {
                    return Err("HTTP redirects are refused".into());
                }
                Ok(response)
            })
            .await
            .map_err(|_| "Remote HTTP connection timed out".to_owned())?
        })
    }

    pub fn body(&self, response: Response<Incoming>) -> Result<Bytes, String> {
        self.runtime.block_on(async {
            tokio::time::timeout(
                DEADLINE,
                Limited::new(response.into_body(), MAX_RESPONSE).collect(),
            )
            .await
            .map_err(|_| "Remote HTTP response timed out".to_owned())?
            .map(|body| body.to_bytes())
            .map_err(|_| "Cannot read remote HTTP response".to_owned())
        })
    }

    /// Wait on the existing event stream; timeout is a local coalescing deadline, never a poll.
    pub fn next_chunk(
        &self,
        body: &mut Incoming,
        timeout: Duration,
    ) -> Result<Option<Bytes>, String> {
        self.runtime.block_on(async {
            match tokio::time::timeout(timeout, async {
                while let Some(frame) = body.frame().await {
                    let frame = frame.map_err(|_| "Remote event stream disconnected".to_owned())?;
                    if let Ok(data) = frame.into_data() {
                        return Ok(Some(data));
                    }
                }
                Err("Remote event stream disconnected".to_owned())
            })
            .await
            {
                Ok(result) => result,
                Err(_) => Ok(None),
            }
        })
    }
}

async fn send<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    stream: T,
    request: Request<Full<Bytes>>,
) -> Result<Response<Incoming>, String> {
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| "HTTP connection failed".to_owned())?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    sender
        .send_request(request)
        .await
        .map_err(|_| "HTTP request failed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_tls_pin_never_reaches_the_http_request() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use rustls::{ServerConfig, ServerConnection, StreamOwned};
        use std::io::Read;
        use std::net::TcpListener;
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let server = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
                )
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("https://{}", listener.local_addr().unwrap());
        let peer = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut stream = StreamOwned::new(ServerConnection::new(server).unwrap(), socket);
            let mut application = [0u8; 1];
            // A rejected TLS handshake must not expose even the first HTTP application byte.
            assert!(!matches!(stream.read(&mut application), Ok(n) if n > 0));
        });
        let client = RemoteClient::new(&origin, Some(&"00".repeat(32))).unwrap();
        let error = client
            .request(
                Method::POST,
                "/api/v1/session/sign-in",
                Zeroizing::new(b"fixture".to_vec()),
                None,
            )
            .unwrap_err();
        assert!(error.contains("TLS handshake failed"));
        peer.join().unwrap();
    }

    #[test]
    fn origin_and_pin_fail_closed_before_opening_a_socket() {
        for invalid in [
            "http://example.invalid",
            "http://127.0.0.2",
            "http://127.1",
            "http://localhost.example.invalid",
            "https://example.invalid/path",
            "https://example.invalid",
            "https://user@example.invalid",
        ] {
            assert!(RemoteClient::new(invalid, None).is_err(), "{invalid}");
        }
        for loopback in ["http://127.0.0.1", "http://[::1]", "http://localhost"] {
            assert!(RemoteClient::new(loopback, None).is_ok(), "{loopback}");
        }
        assert!(RemoteClient::new("https://example.invalid", Some("not-a-pin")).is_err());
        assert!(RemoteClient::new("https://example.invalid", Some(&"ab".repeat(32))).is_ok());
    }
}
