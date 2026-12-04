//! Portable shared machine-wide local ingress building blocks (ADR-0047, refining ADR-0046).
//!
//! Pure sync Rust (`std::thread`), `#![forbid(unsafe_code)]`, zero OS conditionals, zero `tokio`,
//! zero `rustls`, zero `org-platform-host` dependency. The async TLS reverse proxy and HQ Switcher
//! live in the leaf crate `org-local-router`; OS adapters sit behind
//! [`bootstrap::LocalIngressPlatform`].

#![forbid(unsafe_code)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

pub mod bootstrap;
pub mod dns;
#[cfg(feature = "pki")]
pub mod pki;
#[cfg(feature = "pki")]
pub mod provider;
pub mod redirect_policy;
pub mod registry;

/// Default offline base domain for the shared machine-wide local ingress router (ADR-0047).
pub const LOCAL_DOMAIN: &str = "agentic-org.internal";

/// Canonical subdomain label for the unnamed/default HQ (`https://app.agentic-org.internal`).
pub const DEFAULT_HQ_SLUG: &str = "app";

/// Apex switcher URL for the default offline base domain.
pub const LOCAL_ORIGIN: &str = "https://agentic-org.internal";

/// Dedicated loopback IPv4 address bound once per machine (`127.0.0.2`).
pub const LOOPBACK_IP: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// Preferred unprivileged UDP port for the single machine RFC 1035 DNS responder (`15352`),
/// cleanly avoiding `UDP *:5353` (mDNS).
pub const DNS_PORT: u16 = 15352;

/// Privileged HTTPS port adopted from PID 1 socket activation.
pub const HTTPS_PORT: u16 = 443;

/// Privileged HTTP redirect port adopted from PID 1 socket activation.
pub const HTTP_PORT: u16 = 80;

/// Single Linux unmanaged dummy link name for split-DNS (`ADR-0047`).
pub const LINUX_DNS_LINK: &str = "agentic-dns0";

/// Single Linux link-local `/32` CIDR assigned to `agentic-dns0`.
pub const LINUX_DNS_LINK_CIDR: &str = "169.254.74.20/32";

/// Subdirectory under the user's application base holding shared machine ingress state & routes.
pub const LOCAL_INGRESS_DIR_NAME: &str = "local-ingress";

/// Owner-only Unix socket filename bound inside each HQ's `<run>` directory for router proxying.
pub const WEB_INGRESS_SOCKET_NAME: &str = "web-ingress.sock";

/// OS credential store key names for machine-wide local ingress private keys (zero plaintext files).
pub const MACHINE_CA_SECRET_NAME: &str = "local-ingress-ca";
pub const MACHINE_LEAF_SECRET_NAME: &str = "local-ingress-leaf";
pub const MACHINE_ID_SECRET_NAME: &str = "local-ingress-machine-id";

/// Socket address for the default embedded RFC 1035 responder (`127.0.0.2:15352`).
pub const fn dns_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), DNS_PORT)
}

/// Socket address for the machine-wide local HTTPS listener (`127.0.0.2:443`).
pub const fn https_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), HTTPS_PORT)
}

/// Socket address for the machine-wide HTTP-to-HTTPS redirect listener (`127.0.0.2:80`).
pub const fn http_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), HTTP_PORT)
}

/// Validates an instance slug suitable as a DNS label under the machine router (`default`, `lab`,
/// `work-1`, etc.). Rejects reserved router labels (`apps`, `__hqs`) and non-DNS characters.
pub fn validate_instance_slug(raw: &str) -> Result<String, String> {
    let label = raw.trim().to_ascii_lowercase();
    if label.is_empty()
        || label.len() > 63
        || label == "apps"
        || label == "__hqs"
        || !label
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !label
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(format!(
            "instance name {raw:?} cannot be mapped to a valid DNS label \
             (use lowercase letters, digits, and hyphens)"
        ));
    }
    Ok(label)
}

/// Maps an optional CLI/host instance name (`None` or `"default"`) to its canonical route & DNS
/// label under the machine router:
/// - unnamed / default HQ -> `"app"` (`https://app.agentic-org.internal`)
/// - named HQ `--name lab` -> `"lab"` (`https://lab.agentic-org.internal`)
/// - rejects named HQ `"app"` (reserved for the default HQ) and `"apps"` / `"__hqs"`.
pub fn instance_route_slug(instance_name: Option<&str>) -> Result<String, String> {
    match instance_name.map(str::trim) {
        None | Some("") | Some("default") => Ok(DEFAULT_HQ_SLUG.to_owned()),
        Some(raw) => {
            let label = validate_instance_slug(raw)?;
            if label == DEFAULT_HQ_SLUG {
                return Err(format!(
                    "instance name {raw:?} is reserved for the default HQ \
                     (https://{DEFAULT_HQ_SLUG}.{LOCAL_DOMAIN}); choose another --name"
                ));
            }
            Ok(label)
        }
    }
}

/// Formats `<slug>.<base_domain>` for an already-validated route slug (`"app"`, `"lab"`, etc.).
pub fn hostname_for_slug(slug: &str, base_domain: &str) -> String {
    format!("{slug}.{base_domain}")
}

/// Maps an instance name (`None` or `"default"` => `"app"`) to its uniform canonical hostname under
/// `base_domain`: `<slug>.<base_domain>` (e.g. `app.agentic-org.internal`,
/// `lab.agentic-org.internal`, or `app.<machine-id>.local.agenticorghq.com`).
pub fn instance_hostname(instance_name: Option<&str>, base_domain: &str) -> Result<String, String> {
    let slug = instance_route_slug(instance_name)?;
    Ok(hostname_for_slug(&slug, base_domain))
}

/// Maps an instance name to its canonical offline `.agentic-org.internal` hostname
/// (`app.agentic-org.internal` or `<name>.agentic-org.internal`).
pub fn instance_domain(instance_name: Option<&str>) -> Result<String, String> {
    instance_hostname(instance_name, LOCAL_DOMAIN)
}

/// Returns the HTTPS origin (`https://<domain>`) for `domain`.
pub fn origin_for_domain(domain: &str) -> String {
    format!("https://{domain}")
}

/// Returns the apex switcher origin (`https://<base_domain>`).
pub fn switcher_origin(base_domain: &str) -> String {
    origin_for_domain(base_domain)
}

/// Probes upward from `preferred` (skipping `reserved`) to find a bindable UDP DNS port on
/// loopback (`127.0.0.1:<port>` is always present even before `127.0.0.2` alias is up).
pub fn pick_free_dns_port(preferred: u16, reserved: &[u16]) -> Option<u16> {
    pick_free_dns_port_with(preferred, reserved, |port| {
        UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)).is_ok()
    })
}

pub fn pick_free_dns_port_with(
    preferred: u16,
    reserved: &[u16],
    is_free: impl Fn(u16) -> bool,
) -> Option<u16> {
    let end = preferred.saturating_add(128).min(u16::MAX - 1);
    (preferred..=end).find(|port| !reserved.contains(port) && is_free(*port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_instance_hostnames_are_uniform_and_validate_labels() {
        assert_eq!(instance_domain(None).unwrap(), "app.agentic-org.internal");
        assert_eq!(
            instance_domain(Some("default")).unwrap(),
            "app.agentic-org.internal"
        );
        assert!(instance_domain(Some("app")).is_err());
        assert_eq!(validate_instance_slug("app").unwrap(), "app");
        assert_eq!(
            instance_domain(Some("Lab-1")).unwrap(),
            "lab-1.agentic-org.internal"
        );
        assert_eq!(
            instance_hostname(Some("work"), "k7m2p9x4q8n3w5v1.local.agenticorghq.com").unwrap(),
            "work.k7m2p9x4q8n3w5v1.local.agenticorghq.com"
        );
        assert!(instance_domain(Some("apps")).is_err());
        assert!(instance_domain(Some("__hqs")).is_err());
        assert!(instance_domain(Some("-bad")).is_err());
        assert!(instance_domain(Some("a.b")).is_err());
        assert_eq!(
            pick_free_dns_port_with(15352, &[15352], |p| p != 15353),
            Some(15354)
        );
    }
}
