//! Validation, single-machine OS artifact constants, and parsing helpers for local-ingress
//! adapters (ADR-0047).

use std::net::Ipv4Addr;
use std::path::{Component, Path};

use super::types::{InstallSpec, LocalIngressTarget, PlatformError, UninstallSpec};

/// Fixed machine-wide loopback IP (`127.0.0.2`).
pub const MACHINE_LOOPBACK_IP: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// Single Linux unmanaged dummy interface for `systemd-resolved` split-DNS (`ADR-0047`).
pub const LINUX_DNS_LINK: &str = "agentic-dns0";

/// Non-routed link-local `/32` CIDR assigned to `agentic-dns0`.
pub const LINUX_DNS_LINK_CIDR: &str = "169.254.74.20/32";

/// Single Linux systemd unit & NetworkManager drop-in names.
pub const LINUX_DNS_UNIT: &str = "agentic-org-dns-link.service";
pub const LINUX_SOCKET_UNIT: &str = "agentic-org-local-ingress.socket";
pub const LINUX_SERVICE_UNIT: &str = "agentic-org-local-ingress.service";
pub const LINUX_NM_CONF: &str = "90-agentic-org-dns.conf";
pub const LINUX_CA_STEM: &str = "agentic-org-local-ca";

/// Canonical Firefox Snap policy CA certificate path on Linux.
pub const LINUX_FIREFOX_CA_PATH: &str = "/etc/firefox/policies/certs/agentic-org-local-ca.pem";

/// Canonical macOS Application Support directory holding the non-LaunchDaemons router plist and
/// public CA PEM copy.
pub const MACOS_SUPPORT_DIR: &str = "/Library/Application Support/agentic-org";

/// Single macOS LaunchDaemon labels and paths.
pub const MACOS_BOOT_LABEL: &str = "com.agentic-org.local-ingress-boot";
pub const MACOS_ROUTER_LABEL: &str = "com.agentic-org.local-ingress";
pub const MACOS_SOCKET_PLIST_PATH: &str =
    "/Library/Application Support/agentic-org/com.agentic-org.local-ingress.plist";
pub const MACOS_BOOT_PLIST_PATH: &str =
    "/Library/LaunchDaemons/com.agentic-org.local-ingress-boot.plist";
pub const MACOS_CA_PEM_PATH: &str = "/Library/Application Support/agentic-org/local-ca.pem";
pub const MACOS_RESOLVER_PATH: &str = "/etc/resolver/agentic-org.internal";

const MAX_CA_PEM_BYTES: usize = 16 * 1024;

/// Validates the single machine-wide [`LocalIngressTarget`] (`127.0.0.2`, valid base domain,
/// non-zero `dns_port`).
pub fn validate_target(target: &LocalIngressTarget) -> Result<(), PlatformError> {
    if target.loopback_ip != MACHINE_LOOPBACK_IP {
        return Err(PlatformError::Failed(format!(
            "machine local-ingress loopback_ip must be {MACHINE_LOOPBACK_IP}, not {}",
            target.loopback_ip
        )));
    }
    if target.dns_port == 0 {
        return Err(PlatformError::Failed(
            "local-ingress dns_port must be non-zero".to_owned(),
        ));
    }
    validate_base_domain(&target.domain)
}

/// Validates an [`InstallSpec`] before rendering any root-owned unit, plist, or trust file.
pub fn validate_install_spec(spec: &InstallSpec) -> Result<(), PlatformError> {
    validate_public_ca_pem(&spec.ca_cert_pem)?;
    validate_account_name(&spec.target_user, "target_user")?;
    validate_account_name(&spec.target_group, "target_group")?;
    validate_abs_safe_path(&spec.agentic_org_bin, "agentic_org_bin")?;
    validate_state_dir_path(&spec.state_dir)?;
    validate_target(&spec.target())?;
    Ok(())
}

/// Validates an [`UninstallSpec`] before root teardown.
pub fn validate_uninstall_spec(spec: &UninstallSpec) -> Result<(), PlatformError> {
    validate_state_dir_path(&spec.state_dir)?;
    if spec.loopback_ip != MACHINE_LOOPBACK_IP {
        return Err(PlatformError::Failed(format!(
            "uninstall loopback_ip must be {MACHINE_LOOPBACK_IP}, not {}",
            spec.loopback_ip
        )));
    }
    validate_base_domain(&spec.domain)
}

/// Validates the base domain for the machine router (`agentic-org.internal` in v1, or
/// `<16-char-base32>.local.agenticorghq.com` in v2).
pub(super) fn validate_base_domain(domain: &str) -> Result<(), PlatformError> {
    if domain == "agentic-org.internal" {
        return Ok(());
    }
    if let Some(id) = domain.strip_suffix(".local.agenticorghq.com") {
        if id.len() == 16 && id.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7')) {
            return Ok(());
        }
    }
    Err(PlatformError::Failed(format!(
        "invalid local-ingress base domain {domain:?}"
    )))
}

/// Returns `/etc/resolver/<domain>` after validating `domain`.
pub fn macos_resolver_path(domain: &str) -> Result<String, PlatformError> {
    validate_base_domain(domain)?;
    Ok(format!("/etc/resolver/{domain}"))
}

/// Formats the headless `sudo` fallback command for privileged machine-router actions.
pub fn format_headless_fallback_command(bin: &Path, cli_action: &str) -> String {
    format!("sudo {} domain {cli_action}", bin.display())
}

/// Ensures `pem` is a bounded public X.509 certificate PEM and NEVER contains a private key.
pub fn validate_public_ca_pem(pem: &str) -> Result<(), PlatformError> {
    let trimmed = pem.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CA_PEM_BYTES {
        return Err(PlatformError::Failed(
            "local CA certificate PEM is empty or exceeds size limit".to_owned(),
        ));
    }
    if trimmed.contains("PRIVATE KEY") {
        return Err(PlatformError::Failed(
            "refusing to install private key material into system trust store".to_owned(),
        ));
    }
    if !trimmed.starts_with("-----BEGIN CERTIFICATE-----")
        || !trimmed.ends_with("-----END CERTIFICATE-----")
    {
        return Err(PlatformError::Failed(
            "local CA certificate PEM must be a valid CERTIFICATE block".to_owned(),
        ));
    }
    Ok(())
}

/// Extracts the configured OS account name from an existing macOS router plist (`<key>UserName</key>`).
pub fn parse_macos_plist_user(plist: &str) -> Option<String> {
    let after_key = plist.split("<key>UserName</key>").nth(1)?;
    let after_open = after_key.split("<string>").nth(1)?;
    let user = after_open.split("</string>").next()?.trim();
    (!user.is_empty()).then(|| user.to_owned())
}

/// Extracts `User=<name>` from an existing Linux systemd `.service` unit.
pub fn parse_linux_service_user(unit: &str) -> Option<String> {
    unit.lines()
        .find_map(|line| line.trim().strip_prefix("User="))
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_owned)
}

/// Parses `nameserver 127.0.0.2` and optional `port <p>` from `/etc/resolver/<domain>`.
pub fn parse_macos_resolver_ip_port(contents: &str) -> Option<(Ipv4Addr, Option<u16>)> {
    let mut ip = None;
    let mut port = None;
    for line in contents.lines() {
        let mut parts = line.split_whitespace();
        match (parts.next(), parts.next()) {
            (Some("nameserver"), Some(val)) => {
                if let Ok(parsed) = val.parse::<Ipv4Addr>() {
                    if parsed == MACHINE_LOOPBACK_IP {
                        ip = Some(parsed);
                    }
                }
            }
            (Some("port"), Some(val)) => {
                if let Ok(parsed) = val.parse::<u16>() {
                    if parsed > 0 {
                        port = Some(parsed);
                    }
                }
            }
            _ => {}
        }
    }
    ip.map(|addr| (addr, port))
}

fn validate_account_name(name: &str, field: &str) -> Result<(), PlatformError> {
    if name.is_empty()
        || name.len() > 64
        || name.starts_with(['-', '.'])
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(PlatformError::Failed(format!(
            "invalid {field} for privileged local-ingress unit"
        )));
    }
    Ok(())
}

fn validate_state_dir_path(path: &Path) -> Result<(), PlatformError> {
    validate_abs_safe_path(path, "state_dir")?;
    if path == Path::new("/") || path == Path::new("/tmp") || path == Path::new("/private/tmp") {
        return Err(PlatformError::Failed(
            "state_dir must not be a shared system directory".to_owned(),
        ));
    }
    Ok(())
}

fn validate_abs_safe_path(path: &Path, field: &str) -> Result<(), PlatformError> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(PlatformError::Failed(format!(
            "{field} must be absolute without `..` components"
        )));
    }
    let Some(text) = path.to_str() else {
        return Err(PlatformError::Failed(format!(
            "{field} must be valid UTF-8"
        )));
    };
    if text.is_empty()
        || text.len() > 1024
        || text
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || matches!(b, b'\n' | b'\r' | b'\0' | b'"' | b'\''))
    {
        return Err(PlatformError::Failed(format!(
            "{field} contains forbidden characters"
        )));
    }
    Ok(())
}
