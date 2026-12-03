//! Portable local domain & HTTPS ingress building blocks for `https://agentic-org.internal`
//! (ADR-0046).
//!
//! Pure sync Rust (`std::thread`), `#![forbid(unsafe_code)]`, zero OS conditionals, zero `tokio`,
//! zero `org-platform-host` dependency. Operating-system setup and teardown sit behind the
//! [`bootstrap::LocalIngressPlatform`] trait implemented in the host layer.

#![forbid(unsafe_code)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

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

/// Default slot number for the primary (`default`) HQ instance (`127.0.0.2`, DNS `15352`).
pub const DEFAULT_SLOT: u8 = 2;

/// First slot number assigned to named instances (`127.0.0.3`, DNS `15353`, ...).
pub const FIRST_NAMED_SLOT: u8 = 3;

/// Base UDP port for slot-symmetry DNS allocation (`preferred_port = DNS_PORT_BASE + slot`).
pub const DNS_PORT_BASE: u16 = 15350;

/// Dedicated loopback IPv4 address bound for the default instance (`127.0.0.2`).
pub const LOOPBACK_IP: Ipv4Addr = Ipv4Addr::new(127, 0, 0, DEFAULT_SLOT);

/// Preferred unprivileged UDP port for the default instance's RFC 1035 responder (`15352`).
///
/// Follows the `15350 + slot` symmetry convention (`127.0.0.2` -> `15352`, `127.0.0.3` -> `15353`,
/// ...), cleanly avoiding `UDP *:5353` (mDNS).
pub const DNS_PORT: u16 = DNS_PORT_BASE + DEFAULT_SLOT as u16;

/// Privileged HTTPS port adopted from PID 1 socket activation.
pub const HTTPS_PORT: u16 = 443;

/// Privileged HTTP redirect port adopted from PID 1 socket activation.
pub const HTTP_PORT: u16 = 80;

/// Prefix of the Local Root CA private key entry in `HostSecrets` (distinct from `tls.*`).
pub const LOCAL_CA_SECRET_PREFIX: &str = "local-ca.";

/// Socket filename used by the long-lived unprivileged FD holder under the user's runtime dir.
pub const FD_BRIDGE_SOCKET_NAME: &str = "local-ingress.sock";

/// Socket address for the default embedded RFC 1035 responder (`127.0.0.2:15352`).
pub const fn dns_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), DNS_PORT)
}

/// Socket address for the default local-domain HTTPS listener (`127.0.0.2:443`).
pub const fn https_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), HTTPS_PORT)
}

/// Socket address for the default local-domain HTTP-to-HTTPS redirect listener (`127.0.0.2:80`).
pub const fn http_listen_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(LOOPBACK_IP), HTTP_PORT)
}

/// Maps an instance name to its canonical `.agentic-org.internal` hostname:
/// - `None` or `Some("default")` -> `"agentic-org.internal"`
/// - `Some("<name>")` -> `"<dns-label>.agentic-org.internal"`
pub fn instance_domain(instance_name: Option<&str>) -> Result<String, String> {
    match instance_name {
        None | Some("default") => Ok(LOCAL_DOMAIN.to_owned()),
        Some(raw) => {
            let label = raw.trim().to_ascii_lowercase();
            if label.is_empty()
                || label.len() > 63
                || label == "apps"
                || label == "default"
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
                    "instance name {raw:?} cannot be mapped to a valid DNS label under \
                     {LOCAL_DOMAIN} (use lowercase letters, digits, and hyphens)"
                ));
            }
            Ok(format!("{label}.{LOCAL_DOMAIN}"))
        }
    }
}

/// Returns the HTTPS origin (`https://<domain>`) for `domain`.
pub fn origin_for_domain(domain: &str) -> String {
    format!("https://{domain}")
}

/// Returns the loopback IPv4 address (`127.0.0.<slot>`) for a valid slot (`2..=254`).
pub const fn slot_loopback_ip(slot: u8) -> Ipv4Addr {
    Ipv4Addr::new(127, 0, 0, slot)
}

/// Extracts the slot number (`2..=254`) from a `127.0.0.<n>` loopback IP.
pub const fn slot_from_loopback_ip(ip: Ipv4Addr) -> Option<u8> {
    let o = ip.octets();
    if o[0] == 127 && o[1] == 0 && o[2] == 0 && o[3] >= 2 && o[3] <= 254 {
        Some(o[3])
    } else {
        None
    }
}

/// Preferred embedded UDP DNS port for `slot` (`15350 + slot`: `15352` for slot 2, `15353` for 3).
pub const fn slot_preferred_dns_port(slot: u8) -> u16 {
    DNS_PORT_BASE + slot as u16
}

/// Linux dummy interface name for `slot` (`agentic-dns2`, `agentic-dns3`, ...).
pub fn slot_linux_dns_link(slot: u8) -> String {
    format!("agentic-dns{slot}")
}

/// Linux link-local `/32` CIDR assigned to `agentic-dns<slot>` (`169.254.74.<slot>/32`).
pub fn slot_linux_dns_cidr(slot: u8) -> String {
    format!("169.254.74.{slot}/32")
}

/// Picks the lowest available slot `n` (`2..=254`) not already present in `used_ips`:
/// - `default` starts at slot `2` (`127.0.0.2`),
/// - named instances start at slot `3` (`127.0.0.3`).
pub fn pick_slot(instance_name: Option<&str>, used_ips: &[Ipv4Addr]) -> Result<u8, String> {
    let start = match instance_name {
        None | Some("default") => DEFAULT_SLOT,
        Some(_) => FIRST_NAMED_SLOT,
    };
    for slot in start..=254 {
        let candidate = slot_loopback_ip(slot);
        if !used_ips.contains(&candidate) {
            return Ok(slot);
        }
    }
    Err("no free 127.0.0.x loopback slot available for local domain ingress".to_owned())
}

/// Probes upward from `preferred` (skipping `reserved`) to find a bindable UDP DNS port.
/// Checks `127.0.0.1:<port>` (always present even before `127.0.0.<n>` alias is created) so
/// wildcard listeners like mDNS (`*:5353`) or other local services never collide.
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
    fn slot_symmetry_and_instance_domain_rules_hold() {
        assert_eq!(instance_domain(None).unwrap(), "agentic-org.internal");
        assert_eq!(
            instance_domain(Some("default")).unwrap(),
            "agentic-org.internal"
        );
        assert_eq!(
            instance_domain(Some("Lab-1")).unwrap(),
            "lab-1.agentic-org.internal"
        );
        assert!(instance_domain(Some("apps")).is_err());
        assert!(instance_domain(Some("-bad")).is_err());
        assert!(instance_domain(Some("a.b")).is_err());

        assert_eq!(slot_loopback_ip(2), Ipv4Addr::new(127, 0, 0, 2));
        assert_eq!(slot_preferred_dns_port(2), 15352);
        assert_eq!(slot_preferred_dns_port(3), 15353);
        assert_eq!(slot_linux_dns_link(2), "agentic-dns2");
        assert_eq!(slot_linux_dns_cidr(3), "169.254.74.3/32");

        assert_eq!(pick_slot(None, &[]).unwrap(), 2);
        assert_eq!(pick_slot(Some("lab"), &[]).unwrap(), 3);
        assert_eq!(
            pick_slot(Some("staging"), &[Ipv4Addr::new(127, 0, 0, 3)]).unwrap(),
            4
        );
        assert_eq!(
            pick_free_dns_port_with(15353, &[15353], |p| p != 15354),
            Some(15355)
        );
    }
}
