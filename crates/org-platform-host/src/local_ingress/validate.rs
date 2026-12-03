//! Validation, per-instance naming, and OS artifact parsing helpers for local-ingress adapters.

use std::net::Ipv4Addr;
use std::path::{Component, Path};

use super::types::{InstallSpec, LocalIngressTarget, PlatformError, UninstallSpec};

/// Canonical dummy interface name for the default instance's Linux `systemd-resolved` split-DNS.
pub const LINUX_DNS_LINK: &str = "agentic-dns2";

/// Non-routed link-local `/32` IP assigned to the default dummy link (`slot 2`).
pub const LINUX_DNS_LINK_CIDR: &str = "169.254.74.2/32";

/// Canonical Firefox Snap policy CA certificate path for the default instance on Linux.
pub const LINUX_FIREFOX_CA_PATH: &str = "/etc/firefox/policies/certs/agentic-org-local-ca.pem";

/// Canonical macOS Application Support directory holding the non-LaunchDaemons socket plists and
/// public CA PEM copies.
pub const MACOS_SUPPORT_DIR: &str = "/Library/Application Support/agentic-org";

/// Canonical macOS socket-activation plist path for the default instance.
pub const MACOS_SOCKET_PLIST_PATH: &str =
    "/Library/Application Support/agentic-org/com.agentic-org.local-ingress.plist";

/// Canonical macOS boot LaunchDaemon path for the default instance.
pub const MACOS_BOOT_PLIST_PATH: &str =
    "/Library/LaunchDaemons/com.agentic-org.local-ingress-boot.plist";

/// Canonical macOS public CA copy for the default instance.
pub const MACOS_CA_PEM_PATH: &str = "/Library/Application Support/agentic-org/local-ca.pem";

/// Canonical macOS resolver file path for the default instance.
pub const MACOS_RESOLVER_PATH: &str = "/etc/resolver/agentic-org.internal";

const MAX_CA_PEM_BYTES: usize = 16 * 1024;

/// Validated per-instance naming suffix (`None` for `default`, `Some("<slug>")` for named).
pub fn instance_slug(target: &LocalIngressTarget) -> Option<&str> {
    target
        .instance_name
        .as_deref()
        .filter(|n| !n.is_empty() && *n != "default")
}

/// Validates a [`LocalIngressTarget`] (strict DNS-label `instance_name`, exact `instance_name`
/// <-> `domain` <-> `slot` <-> `127.0.0.<slot>` correspondence, and non-zero `dns_port`).
pub fn validate_target(target: &LocalIngressTarget) -> Result<(), PlatformError> {
    if !(2..=254).contains(&target.slot) {
        return Err(PlatformError::Failed(format!(
            "local-ingress slot {} must be between 2 and 254",
            target.slot
        )));
    }
    if target.loopback_ip != Ipv4Addr::new(127, 0, 0, target.slot) {
        return Err(PlatformError::Failed(format!(
            "loopback_ip {} must equal 127.0.0.{}",
            target.loopback_ip, target.slot
        )));
    }
    if target.dns_port == 0 {
        return Err(PlatformError::Failed(
            "local-ingress dns_port must be non-zero".to_owned(),
        ));
    }
    validate_instance_domain_binding(
        target.instance_name.as_deref(),
        &target.domain,
        Some(target.slot),
    )
}

/// Validates an [`UninstallSpec`] before root teardown: enforces strict `instance_name` <->
/// `domain` binding and requires `(loopback_ip, slot)` to be either both absent or mutually
/// consistent with `instance_name`.
pub fn validate_uninstall_spec(spec: &UninstallSpec) -> Result<(), PlatformError> {
    validate_abs_safe_path(&spec.bridge_socket_path, "bridge_socket_path")?;
    match (spec.loopback_ip, spec.slot) {
        (None, None) => {
            validate_instance_domain_binding(spec.instance_name.as_deref(), &spec.domain, None)
        }
        (Some(ip), Some(slot)) => {
            if !(2..=254).contains(&slot) || ip != Ipv4Addr::new(127, 0, 0, slot) {
                return Err(PlatformError::Failed(format!(
                    "uninstall loopback_ip {ip} does not match slot {slot}"
                )));
            }
            validate_instance_domain_binding(
                spec.instance_name.as_deref(),
                &spec.domain,
                Some(slot),
            )
        }
        _ => Err(PlatformError::Failed(
            "uninstall loopback_ip and slot must either both be present or both be omitted"
                .to_owned(),
        )),
    }
}

fn validate_instance_domain_binding(
    instance_name: Option<&str>,
    domain: &str,
    slot: Option<u8>,
) -> Result<(), PlatformError> {
    validate_local_domain(domain)?;
    match instance_name.filter(|n| *n != "default") {
        None => {
            if domain != "agentic-org.internal" {
                return Err(PlatformError::Failed(format!(
                    "default instance must target agentic-org.internal, not {domain:?}"
                )));
            }
            if let Some(s) = slot {
                if s != 2 {
                    return Err(PlatformError::Failed(format!(
                        "default instance must use slot 2, not {s}"
                    )));
                }
            }
        }
        Some(slug) => {
            if !is_valid_instance_slug(slug) {
                return Err(PlatformError::Failed(format!(
                    "invalid local-ingress instance_name {slug:?}"
                )));
            }
            let expected = format!("{slug}.agentic-org.internal");
            if domain != expected {
                return Err(PlatformError::Failed(format!(
                    "named instance {slug:?} must target {expected:?}, not {domain:?}"
                )));
            }
            if let Some(s) = slot {
                if s < 3 {
                    return Err(PlatformError::Failed(format!(
                        "named instance {slug:?} must use slot >= 3, not {s}"
                    )));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn is_valid_instance_slug(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 32
        && label != "apps"
        && label != "default"
        && label
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && label
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(super) fn validate_local_domain(domain: &str) -> Result<(), PlatformError> {
    if domain == "agentic-org.internal" {
        return Ok(());
    }
    if let Some(label) = domain.strip_suffix(".agentic-org.internal") {
        let valid = !label.is_empty()
            && label.len() <= 63
            && !label.contains('.')
            && label != "apps"
            && label != "default"
            && label
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if valid {
            return Ok(());
        }
    }
    Err(PlatformError::Failed(format!(
        "invalid local-ingress domain {domain:?}"
    )))
}

/// Parses `nameserver 127.0.0.<n>` and optional `port <p>` from a macOS `/etc/resolver/<domain>` file.
pub fn parse_macos_resolver_ip_port(contents: &str) -> Option<(Ipv4Addr, Option<u16>)> {
    let mut ip = None;
    let mut port = None;
    for line in contents.lines() {
        let mut parts = line.split_whitespace();
        match (parts.next(), parts.next()) {
            (Some("nameserver"), Some(val)) => {
                if let Ok(parsed) = val.parse::<Ipv4Addr>() {
                    let o = parsed.octets();
                    if o[0] == 127 && o[1] == 0 && o[2] == 0 && (2..=254).contains(&o[3]) {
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

/// Parses `ListenStream=127.0.0.<n>:443` from a systemd `.socket` unit file.
pub fn parse_linux_socket_loopback_ip(contents: &str) -> Option<Ipv4Addr> {
    for line in contents.lines() {
        if let Some(rest) = line.trim().strip_prefix("ListenStream=") {
            if let Some(host) = rest.strip_suffix(":443") {
                if let Ok(parsed) = host.parse::<Ipv4Addr>() {
                    let o = parsed.octets();
                    if o[0] == 127 && o[1] == 0 && o[2] == 0 && (2..=254).contains(&o[3]) {
                        return Some(parsed);
                    }
                }
            }
        }
    }
    None
}

pub fn linux_dns_link(slot: u8) -> String {
    format!("agentic-dns{slot}")
}

pub fn linux_dns_link_cidr(slot: u8) -> String {
    format!("169.254.74.{slot}/32")
}

pub fn linux_unit_names(target: &LocalIngressTarget) -> (String, String, String, String) {
    match instance_slug(target) {
        Some(slug) => (
            format!("agentic-org-dns-link-{slug}.service"),
            format!("agentic-org-local-ingress-{slug}.socket"),
            format!("agentic-org-local-ingress-{slug}.service"),
            format!("90-agentic-org-dns-{slug}.conf"),
        ),
        None => (
            "agentic-org-dns-link.service".to_owned(),
            "agentic-org-local-ingress.socket".to_owned(),
            "agentic-org-local-ingress.service".to_owned(),
            "90-agentic-org-dns.conf".to_owned(),
        ),
    }
}

pub fn linux_ca_file_stem(target: &LocalIngressTarget) -> String {
    match instance_slug(target) {
        Some(slug) => format!("agentic-org-local-ca-{slug}"),
        None => "agentic-org-local-ca".to_owned(),
    }
}

pub fn macos_labels_and_paths(
    target: &LocalIngressTarget,
) -> (String, String, String, String, String, String) {
    let resolver = format!("/etc/resolver/{}", target.domain);
    match instance_slug(target) {
        Some(slug) => {
            let boot_label = format!("com.agentic-org.local-ingress-boot.{slug}");
            let sock_label = format!("com.agentic-org.local-ingress.{slug}");
            let boot_plist = format!("/Library/LaunchDaemons/{boot_label}.plist");
            let sock_plist = format!("{MACOS_SUPPORT_DIR}/{sock_label}.plist");
            let ca_pem = format!("{MACOS_SUPPORT_DIR}/local-ca.{slug}.pem");
            (
                boot_label, sock_label, boot_plist, sock_plist, ca_pem, resolver,
            )
        }
        None => (
            "com.agentic-org.local-ingress-boot".to_owned(),
            "com.agentic-org.local-ingress".to_owned(),
            MACOS_BOOT_PLIST_PATH.to_owned(),
            MACOS_SOCKET_PLIST_PATH.to_owned(),
            MACOS_CA_PEM_PATH.to_owned(),
            resolver,
        ),
    }
}

/// Validates an [`InstallSpec`] before rendering any root-owned unit, plist, or trust file.
pub fn validate_install_spec(spec: &InstallSpec) -> Result<(), PlatformError> {
    validate_public_ca_pem(&spec.ca_cert_pem)?;
    validate_account_name(&spec.target_user, "target_user")?;
    validate_account_name(&spec.target_group, "target_group")?;
    validate_abs_safe_path(&spec.agentic_org_bin, "agentic_org_bin")?;
    validate_abs_safe_path(&spec.bridge_socket_path, "bridge_socket_path")?;
    validate_target(&spec.target())?;
    Ok(())
}

/// Formats the headless `sudo` fallback command, appending `--name <instance>` whenever the
/// target instance name is non-default and a valid DNS-label slug.
pub fn format_headless_fallback_command(
    bin: &Path,
    cli_action: &str,
    instance_name: Option<&str>,
) -> String {
    match instance_name.filter(|n| *n != "default" && is_valid_instance_slug(n)) {
        Some(name) => format!("sudo {} domain {cli_action} --name {name}", bin.display()),
        None => format!("sudo {} domain {cli_action}", bin.display()),
    }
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
