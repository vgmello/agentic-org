//! Portable local domain & HTTPS ingress building blocks for `https://agentic-org.internal`
//! (ADR-0046).
//!
//! Pure sync Rust (`std::thread`), `#![forbid(unsafe_code)]`, zero OS conditionals, zero `tokio`,
//! zero `org-platform-host` dependency. Operating-system setup and teardown sit behind the
//! [`bootstrap::LocalIngressPlatform`] trait implemented in the host layer.

#![forbid(unsafe_code)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

pub mod bootstrap;
pub mod dns;
pub mod fd_bridge;
#[cfg(feature = "pki")]
pub mod pki;
pub mod redirect_policy;

/// Canonical local domain name for the Main HQ instance (ADR-0046).
pub const LOCAL_DOMAIN: &str = "agentic-org.internal";

/// Canonical HTTPS origin for the Main HQ instance.
pub const LOCAL_ORIGIN: &str = "https://agentic-org.internal";

/// Dedicated loopback IPv4 address bound for local DNS, HTTPS (`:443`), and HTTP (`:80`).
pub const LOOPBACK_IP: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// Unprivileged UDP port served by the embedded RFC 1035 split-DNS responder.
///
/// Uses `15353` rather than `5353` (mDNS) so macOS/Linux hosts running mDNSResponder, Brave, or
/// adb on `UDP *:5353` never collide with `127.0.0.2:15353`.
pub const DNS_PORT: u16 = 15353;

/// Privileged HTTPS port adopted from PID 1 socket activation.
pub const HTTPS_PORT: u16 = 443;

/// Privileged HTTP redirect port adopted from PID 1 socket activation.
pub const HTTP_PORT: u16 = 80;

/// Prefix of the Local Root CA private key entry in `HostSecrets` (distinct from `tls.*`).
pub const LOCAL_CA_SECRET_PREFIX: &str = "local-ca.";

/// Socket filename used by the long-lived unprivileged FD holder under the user's runtime dir.
pub const FD_BRIDGE_SOCKET_NAME: &str = "local-ingress.sock";

/// Socket address for the embedded RFC 1035 responder (`127.0.0.2:15353`).
pub const fn dns_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), DNS_PORT)
}

/// Socket address for the local-domain HTTPS listener (`127.0.0.2:443`).
pub const fn https_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), HTTPS_PORT)
}

/// Socket address for the local-domain HTTP-to-HTTPS redirect listener (`127.0.0.2:80`).
pub const fn http_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), HTTP_PORT)
}
