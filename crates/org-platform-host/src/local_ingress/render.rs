//! Pure rendering, validation, and parsing helpers shared across Linux, macOS, and unit tests.
//!
//! Compiled unconditionally on every platform so Linux unit tests exercise macOS plist rendering
//! and macOS unit tests exercise Linux systemd/NetworkManager/Firefox/`/proc/net/tcp` logic.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path};

use serde_json::{json, Map, Value};

use super::types::{InstallSpec, LocalIngressTarget, PlatformError, PortConflict};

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

/// Validates a [`LocalIngressTarget`] (domain, loopback IP `127.0.0.<slot>`, slot `2..=254`,
/// non-zero DNS port, and optional instance name).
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
    validate_local_domain(&target.domain)?;
    if let Some(name) = target.instance_name.as_deref() {
        validate_account_name(name, "instance_name")?;
    }
    Ok(())
}

fn validate_local_domain(domain: &str) -> Result<(), PlatformError> {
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
/// target instance name is non-default and safe.
pub fn format_headless_fallback_command(
    bin: &Path,
    cli_action: &str,
    instance_name: Option<&str>,
) -> String {
    match instance_name
        .filter(|n| *n != "default" && validate_account_name(n, "instance_name").is_ok())
    {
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

/// Parses the major version number from `systemctl --version` output (e.g. `systemd 259 (...)`).
pub fn parse_systemd_major_version(output: &str) -> Option<u32> {
    let first_line = output.lines().next()?.trim();
    let rest = first_line.strip_prefix("systemd")?.trim_start();
    let token = rest.split_whitespace().next()?;
    let digits: String = token.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// Checks whether `/etc/resolv.conf` points to `systemd-resolved` stub mode (via symlink target
/// or file contents referencing `127.0.0.53`).
pub fn is_resolv_conf_stub_mode(symlink_target: Option<&str>, contents: &str) -> bool {
    if let Some(target) = symlink_target {
        if target.contains("stub-resolv.conf") {
            return true;
        }
    }
    contents.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with('#') && trimmed == "nameserver 127.0.0.53"
    })
}

/// Renders the Linux split-DNS dummy-link systemd unit for `target`.
pub fn render_linux_dns_link_service(target: &LocalIngressTarget) -> String {
    let link = linux_dns_link(target.slot);
    let cidr = linux_dns_link_cidr(target.slot);
    format!(
        "[Unit]\n\
         Description=Agentic Org local split-DNS link ({domain})\n\
         After=systemd-resolved.service\n\
         Wants=systemd-resolved.service\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         RemainAfterExit=yes\n\
         ExecStart=/bin/sh -ec 'ip link show {link} >/dev/null 2>&1 || ip link add {link} type dummy; ip addr replace {cidr} dev {link}; ip link set {link} up; resolvectl dns {link} {ip}:{dns_port}; resolvectl domain {link} ~{domain}; resolvectl default-route {link} false; resolvectl flush-caches'\n\
         ExecStop=/bin/sh -c 'resolvectl revert {link} >/dev/null 2>&1 || true; ip link del {link} >/dev/null 2>&1 || true'\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        domain = target.domain,
        ip = target.loopback_ip,
        dns_port = target.dns_port,
    )
}

/// Renders the NetworkManager unmanaged-devices drop-in for `target`.
pub fn render_linux_nm_unmanaged_conf(target: &LocalIngressTarget) -> String {
    let link = linux_dns_link(target.slot);
    format!("[keyfile]\nunmanaged-devices=interface-name:{link}\n")
}

/// Renders the Linux systemd `.socket` unit for `target` (deliberately NO `BindToDevice=lo`).
pub fn render_linux_socket_unit(target: &LocalIngressTarget) -> String {
    let ip = target.loopback_ip;
    format!(
        "[Unit]\n\
         Description=Agentic Org local HTTPS and HTTP redirect sockets ({ip}:443, :80)\n\
         \n\
         [Socket]\n\
         ListenStream={ip}:443\n\
         ListenStream={ip}:80\n\
         FreeBind=no\n\
         NoDelay=true\n\
         \n\
         [Install]\n\
         WantedBy=sockets.target\n"
    )
}

/// Renders the Linux systemd `.service` unit for `spec`.
pub fn render_linux_service_unit(spec: &InstallSpec) -> Result<String, PlatformError> {
    validate_install_spec(spec)?;
    let target = spec.target();
    let (_, socket_unit, _, _) = linux_unit_names(&target);
    let bin = systemd_quote_arg(&spec.agentic_org_bin.to_string_lossy());
    let sock = systemd_quote_arg(&spec.bridge_socket_path.to_string_lossy());
    Ok(format!(
        "[Unit]\n\
         Description=Agentic Org unprivileged local ingress FD holder ({domain})\n\
         Requires={socket_unit}\n\
         After={socket_unit}\n\
         \n\
         [Service]\n\
         Type=simple\n\
         User={user}\n\
         Group={group}\n\
         ExecStart={bin} domain _fd-holder --socket {sock}\n\
         Restart=on-failure\n\
         RestartSec=1s\n\
         NoNewPrivileges=yes\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        domain = spec.domain,
        user = spec.target_user,
        group = spec.target_group,
    ))
}

fn systemd_quote_arg(arg: &str) -> String {
    let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Merges `cert_path` into Firefox's `policies.json` `policies.Certificates.Install` array,
/// preserving every existing key and certificate entry. Refuses malformed or non-object JSON
/// instead of silently overwriting operator policies.
pub fn merge_firefox_policies_json(
    existing: Option<&str>,
    cert_path: &str,
) -> Result<String, PlatformError> {
    let mut root: Value = match existing {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(text).map_err(|err| {
            PlatformError::Failed(format!(
                "existing /etc/firefox/policies/policies.json is not valid JSON: {err}"
            ))
        })?,
        _ => json!({}),
    };
    let root_obj = root.as_object_mut().ok_or_else(|| {
        PlatformError::Failed(
            "/etc/firefox/policies/policies.json must be a JSON object".to_owned(),
        )
    })?;
    let policies = root_obj
        .entry("policies")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| {
            PlatformError::Failed(
                "/etc/firefox/policies/policies.json 'policies' field must be an object".to_owned(),
            )
        })?;
    let certs = policies
        .entry("Certificates")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| {
            PlatformError::Failed(
                "/etc/firefox/policies/policies.json 'Certificates' field must be an object"
                    .to_owned(),
            )
        })?;
    let install = certs
        .entry("Install")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| {
            PlatformError::Failed(
                "/etc/firefox/policies/policies.json 'Install' field must be an array".to_owned(),
            )
        })?;
    if !install.iter().any(|v| v.as_str() == Some(cert_path)) {
        install.push(Value::String(cert_path.to_owned()));
    }
    serde_json::to_string_pretty(&root)
        .map(|mut s| {
            s.push('\n');
            s
        })
        .map_err(|err| PlatformError::Failed(format!("serialize Firefox policies.json: {err}")))
}

/// Surgically removes ONLY `cert_path` from Firefox's `policies.json`, preserving all other
/// policies and certificates. Returns `Ok(None)` if the file should be left untouched (not found
/// or didn't contain our entry), or `Ok(Some(updated_json))` when updated.
pub fn remove_from_firefox_policies_json(
    existing: &str,
    cert_path: &str,
) -> Result<Option<String>, PlatformError> {
    if existing.trim().is_empty() {
        return Ok(None);
    }
    let mut root: Value = serde_json::from_str(existing).map_err(|err| {
        PlatformError::Failed(format!(
            "existing /etc/firefox/policies/policies.json is not valid JSON: {err}"
        ))
    })?;
    let Some(root_obj) = root.as_object_mut() else {
        return Ok(None);
    };
    let Some(policies) = root_obj.get_mut("policies").and_then(Value::as_object_mut) else {
        return Ok(None);
    };
    let Some(certs) = policies
        .get_mut("Certificates")
        .and_then(Value::as_object_mut)
    else {
        return Ok(None);
    };
    let Some(install) = certs.get_mut("Install").and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let before = install.len();
    install.retain(|v| v.as_str() != Some(cert_path));
    if install.len() == before {
        return Ok(None);
    }
    if install.is_empty() {
        certs.remove("Install");
    }
    if certs.is_empty() {
        policies.remove("Certificates");
    }
    serde_json::to_string_pretty(&root)
        .map(|mut s| {
            s.push('\n');
            Some(s)
        })
        .map_err(|err| PlatformError::Failed(format!("serialize Firefox policies.json: {err}")))
}

/// Parses Linux `/proc/net/tcp` and `/proc/net/tcp6` contents for listeners on `:443` or `:80`
/// that conflict with `target_ip:443` / `target_ip:80`.
///
/// Wildcard listeners (`0.0.0.0`, `::`) ALWAYS conflict. Specific `target_ip` listeners conflict
/// only when `own_socket_active` is `false`.
pub fn parse_proc_net_tcp_conflicts(
    tcp4: &str,
    tcp6: &str,
    target_ip: Ipv4Addr,
    own_socket_active: bool,
) -> Vec<PortConflict> {
    let v4 = tcp4
        .lines()
        .skip(1)
        .filter_map(parse_proc_tcp4_listen_line)
        .filter_map(|(ip, port)| classify_v4_conflict(ip, port, target_ip, own_socket_active));
    let v6 = tcp6
        .lines()
        .skip(1)
        .filter_map(parse_proc_tcp6_listen_line)
        .filter_map(|(ip, port)| classify_v6_conflict(ip, port, target_ip, own_socket_active));
    v4.chain(v6).collect()
}

fn classify_v4_conflict(
    ip: Ipv4Addr,
    port: u16,
    target_ip: Ipv4Addr,
    own_socket_active: bool,
) -> Option<PortConflict> {
    if port != 443 && port != 80 {
        return None;
    }
    if ip.is_unspecified() {
        return Some(PortConflict {
            port,
            address: format!("{ip}:{port}"),
            detail: format!(
                "wildcard IPv4 listener on 0.0.0.0:{port} conflicts with {target_ip}:{port}"
            ),
        });
    }
    if ip == target_ip && !own_socket_active {
        return Some(PortConflict {
            port,
            address: format!("{ip}:{port}"),
            detail: format!("another process is already listening on {target_ip}:{port}"),
        });
    }
    None
}

fn classify_v6_conflict(
    ip: Ipv6Addr,
    port: u16,
    target_ip: Ipv4Addr,
    own_socket_active: bool,
) -> Option<PortConflict> {
    if port != 443 && port != 80 {
        return None;
    }
    if ip.is_unspecified() {
        return Some(PortConflict {
            port,
            address: format!("[{ip}]:{port}"),
            detail: format!("wildcard IPv6 listener on [::]:{port} may shadow {target_ip}:{port}"),
        });
    }
    if ip.to_ipv4_mapped() == Some(target_ip) && !own_socket_active {
        return Some(PortConflict {
            port,
            address: format!("[{ip}]:{port}"),
            detail: format!("another process is already listening on {target_ip}:{port}"),
        });
    }
    None
}

/// Parses `lsof -nP -F cn -iTCP:80,443 -sTCP:LISTEN` field output on macOS, handling process
/// names with spaces and flagging `target_ip:{port}` listeners when `own_socket_active` is
/// `false`.
///
/// Unlike Linux, BSD/macOS permits specific-IP `127.0.0.<n>:443` / `:80` listeners to coexist
/// cleanly with wildcard (`*:443`, `[::]:443`, `0.0.0.0:443`) listeners such as Tailscale's
/// `IPNExtension`, so wildcard listeners are NOT blocking conflicts on macOS.
pub fn parse_macos_lsof_conflicts(
    output: &str,
    target_ip: Ipv4Addr,
    own_socket_active: bool,
) -> Vec<PortConflict> {
    let target_host = target_ip.to_string();
    let mut conflicts = Vec::new();
    let mut command = "unknown";
    for line in output.lines() {
        if let Some(cmd) = line.strip_prefix('c') {
            command = if cmd.is_empty() { "unknown" } else { cmd };
        } else if let Some(endpoint) = line.strip_prefix('n') {
            if let Some(conflict) =
                classify_lsof_endpoint(command, endpoint, &target_host, own_socket_active)
            {
                conflicts.push(conflict);
            }
        }
    }
    conflicts
}

fn classify_lsof_endpoint(
    command: &str,
    endpoint: &str,
    target_host: &str,
    own_socket_active: bool,
) -> Option<PortConflict> {
    let (host, port_str) = endpoint.rsplit_once(':')?;
    let port: u16 = port_str.parse().ok()?;
    if port != 443 && port != 80 {
        return None;
    }
    if host == target_host && !own_socket_active {
        return Some(PortConflict {
            port,
            address: endpoint.to_owned(),
            detail: format!(
                "another process ({command}) is already listening on {target_host}:{port}"
            ),
        });
    }
    None
}

fn parse_proc_tcp4_listen_line(line: &str) -> Option<(Ipv4Addr, u16)> {
    let mut fields = line.split_whitespace();
    let _slot = fields.next()?;
    let local = fields.next()?;
    let _remote = fields.next()?;
    let state = fields.next()?;
    if state != "0A" {
        return None;
    }
    let (ip_hex, port_hex) = local.split_once(':')?;
    if ip_hex.len() != 8 {
        return None;
    }
    let raw_ip = u32::from_str_radix(ip_hex, 16).ok()?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    Some((Ipv4Addr::from(raw_ip.to_ne_bytes()), port))
}

fn parse_proc_tcp6_listen_line(line: &str) -> Option<(Ipv6Addr, u16)> {
    let mut fields = line.split_whitespace();
    let _slot = fields.next()?;
    let local = fields.next()?;
    let _remote = fields.next()?;
    let state = fields.next()?;
    if state != "0A" {
        return None;
    }
    let (ip_hex, port_hex) = local.split_once(':')?;
    if ip_hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (idx, chunk) in ip_hex.as_bytes().as_chunks::<8>().0.iter().enumerate() {
        let word_str = std::str::from_utf8(chunk).ok()?;
        let word = u32::from_str_radix(word_str, 16).ok()?;
        bytes[idx * 4..(idx + 1) * 4].copy_from_slice(&word.to_ne_bytes());
    }
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    Some((Ipv6Addr::from(bytes), port))
}

/// Renders `/etc/resolver/<domain>` for macOS.
pub fn render_macos_resolver(target: &LocalIngressTarget) -> String {
    format!(
        "nameserver {}\nport {}\n",
        target.loopback_ip, target.dns_port
    )
}

/// Renders the serialized macOS boot LaunchDaemon plist, which adds the `127.0.0.<slot>` loopback
/// alias BEFORE bootstrapping the instance's socket-activated plist.
pub fn render_macos_boot_plist(target: &LocalIngressTarget) -> String {
    let (boot_label, sock_label, _, sock_plist, _, _) = macos_labels_and_paths(target);
    let ip = target.loopback_ip;
    let script = format!(
        "/sbin/ifconfig lo0 alias {ip} up && \
         (/bin/launchctl bootout system/{sock_label} >/dev/null 2>&1 || true) && \
         /bin/launchctl bootstrap system \"{sock_plist}\""
    );
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
           <key>Label</key>\n\
           <string>{boot_label}</string>\n\
           <key>ProgramArguments</key>\n\
           <array>\n\
             <string>/bin/sh</string>\n\
             <string>-ec</string>\n\
             <string>{script}</string>\n\
           </array>\n\
           <key>RunAtLoad</key>\n\
           <true/>\n\
         </dict>\n\
         </plist>\n",
        boot_label = xml_escape(&boot_label),
        script = xml_escape(&script),
    )
}

/// Renders the per-instance macOS socket-activation plist (stored outside `/Library/LaunchDaemons`
/// and bootstrapped only after `lo0 alias <ip> up`).
pub fn render_macos_socket_plist(spec: &InstallSpec) -> Result<String, PlatformError> {
    validate_install_spec(spec)?;
    let (_, sock_label, _, _, _, _) = macos_labels_and_paths(&spec.target());
    let bin = xml_escape(&spec.agentic_org_bin.to_string_lossy());
    let sock = xml_escape(&spec.bridge_socket_path.to_string_lossy());
    let user = xml_escape(&spec.target_user);
    let group = xml_escape(&spec.target_group);
    let ip = spec.loopback_ip;
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
           <key>Label</key>\n\
           <string>{sock_label}</string>\n\
           <key>UserName</key>\n\
           <string>{user}</string>\n\
           <key>GroupName</key>\n\
           <string>{group}</string>\n\
           <key>RunAtLoad</key>\n\
           <true/>\n\
           <key>KeepAlive</key>\n\
           <dict>\n\
             <key>SuccessfulExit</key>\n\
             <false/>\n\
           </dict>\n\
           <key>ProgramArguments</key>\n\
           <array>\n\
             <string>{bin}</string>\n\
             <string>domain</string>\n\
             <string>_fd-holder</string>\n\
             <string>--socket</string>\n\
             <string>{sock}</string>\n\
           </array>\n\
           <key>Sockets</key>\n\
           <dict>\n\
             <key>https</key>\n\
             <dict>\n\
               <key>SockNodeName</key>\n\
               <string>{ip}</string>\n\
               <key>SockServiceName</key>\n\
               <string>443</string>\n\
               <key>SockType</key>\n\
               <string>stream</string>\n\
               <key>SockFamily</key>\n\
               <string>IPv4</string>\n\
             </dict>\n\
             <key>http</key>\n\
             <dict>\n\
               <key>SockNodeName</key>\n\
               <string>{ip}</string>\n\
               <key>SockServiceName</key>\n\
               <string>80</string>\n\
               <key>SockType</key>\n\
               <string>stream</string>\n\
               <key>SockFamily</key>\n\
               <string>IPv4</string>\n\
             </dict>\n\
           </dict>\n\
         </dict>\n\
         </plist>\n",
        sock_label = xml_escape(&sock_label),
    ))
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Computes the uppercase 40-hex SHA-1 fingerprint of the first PEM `CERTIFICATE` block, as
/// required by macOS `security delete-certificate -Z <sha1> /Library/Keychains/System.keychain`.
pub fn pem_cert_sha1_hex(pem: &str) -> Option<String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let start = pem.find(BEGIN)? + BEGIN.len();
    let rest = &pem[start..];
    let end = rest.find(END)?;
    let der = decode_pem_base64(&rest[..end])?;
    if der.is_empty() {
        return None;
    }
    let digest = sha1_digest(&der);
    let mut hex = String::with_capacity(40);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02X}");
    }
    Some(hex)
}

fn decode_pem_base64(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    let mut padding = 0usize;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return None;
        }
        vals.push(base64_value(byte)?);
    }
    if !(vals.len() + padding).is_multiple_of(4) || padding > 2 {
        return None;
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    for chunk in vals.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        out.push((chunk[0] << 2) | (chunk[1] >> 4));
        if chunk.len() >= 3 {
            out.push((chunk[1] << 4) | (chunk[2] >> 2));
        }
        if chunk.len() == 4 {
            out.push((chunk[2] << 6) | chunk[3]);
        }
    }
    Some(out)
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// FIPS 180-4 SHA-1 used solely to identify a certificate for macOS Keychain deletion (`-Z`).
pub(super) fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 20];
    for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *chunk = word.to_be_bytes();
    }
    out
}
