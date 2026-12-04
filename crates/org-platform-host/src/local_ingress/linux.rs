//! GNU/Linux local-ingress OS adapter (ADR-0046 / TASK-381, live-verified on Ubuntu 26.04 /
//! systemd 259).
//!
//! - Split-DNS via reboot-persistent dummy link `agentic-dns<slot>` (`169.254.74.<slot>/32`)
//!   routed to `127.0.0.<slot>:<dns_port>` for `~<domain>` ONLY (never touches `/etc/hosts` or
//!   global `resolved.conf.d`).
//! - PID 1 socket activation on `127.0.0.<slot>:443` & `127.0.0.<slot>:80` (NO `BindToDevice=lo`),
//!   launching unprivileged `agentic-org domain _fd-holder`.
//! - System trust store (Debian/Ubuntu, RHEL/Fedora, Arch) + Firefox Snap `policies.json` merge.
//! - Elevation: direct when `euid == 0`, `pkexec` when graphical session is present, or
//!   `HeadlessFallbackRequired` with copyable `sudo` command otherwise.

#![deny(unsafe_op_in_unsafe_fn)]

use std::fs::{self, Permissions};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use org_platform::fs::{
    find_safe_executable_in_dirs, find_safe_setuid_root_executable_in_dirs, open_nofollow_ro,
    resolve_safe_executable_file, write_owner_only_file,
};
use org_platform::posix::effective_uid;
use org_platform::socket::rights;

use super::render::{
    format_headless_fallback_command, is_resolv_conf_stub_mode, linux_ca_file_stem, linux_dns_link,
    linux_unit_names, merge_firefox_policies_json, parse_linux_socket_loopback_ip,
    parse_proc_net_tcp_conflicts, parse_systemd_major_version, remove_from_firefox_policies_json,
    render_linux_dns_link_service, render_linux_nm_unmanaged_conf, render_linux_service_unit,
    render_linux_socket_unit, validate_install_spec, validate_target, validate_uninstall_spec,
};
use super::spec_file::{safe_remove_bridge_socket, TempSpecFile};
use super::types::{
    ActivatedListeners, ElevationNoticeTiming, InstallSpec, LocalIngressTarget, PlatformError,
    PlatformStatus, PortConflict, PreflightReport, RootApplySpec, UninstallSpec,
};

const MIN_SYSTEMD_VERSION: u32 = 246;
const SD_LISTEN_FDS_START: RawFd = 3;

const SYSTEMD_DIR: &str = "/etc/systemd/system";
const NM_CONF_DIR: &str = "/etc/NetworkManager/conf.d";

const DEBIAN_CA_DIR: &str = "/usr/local/share/ca-certificates";
const RHEL_CA_DIR: &str = "/etc/pki/ca-trust/source/anchors";
const ARCH_CA_DIR: &str = "/etc/ca-certificates/trust-source/anchors";

const FIREFOX_POLICIES_DIR: &str = "/etc/firefox/policies";
const FIREFOX_CERTS_DIR: &str = "/etc/firefox/policies/certs";
const FIREFOX_POLICIES_PATH: &str = "/etc/firefox/policies/policies.json";

const MAX_READ_BYTES: u64 = 1024 * 1024;
const SYSTEM_BIN_DIRS: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

fn linux_ca_paths(target: &LocalIngressTarget) -> (String, String, String, String) {
    let stem = linux_ca_file_stem(target);
    (
        format!("{DEBIAN_CA_DIR}/{stem}.crt"),
        format!("{RHEL_CA_DIR}/{stem}.pem"),
        format!("{ARCH_CA_DIR}/{stem}.crt"),
        format!("{FIREFOX_CERTS_DIR}/{stem}.pem"),
    )
}

pub(super) fn preflight(target: &LocalIngressTarget) -> Result<PreflightReport, PlatformError> {
    validate_target(target)?;
    let mut issues = Vec::new();
    let mut notes = Vec::new();

    match run_capture("systemctl", &["--version"]) {
        Ok(out) => match parse_systemd_major_version(&out) {
            Some(ver) if ver >= MIN_SYSTEMD_VERSION => {
                notes.push(format!("systemd {ver} detected"));
            }
            Some(ver) => issues.push(format!(
                "systemd {ver} is older than required minimum {MIN_SYSTEMD_VERSION}"
            )),
            None => {
                issues.push("unable to parse systemd version from `systemctl --version`".to_owned())
            }
        },
        Err(err) => issues.push(format!("systemd is unavailable: {err}")),
    }

    match systemctl_is_active("systemd-resolved") {
        true => notes.push("systemd-resolved is active".to_owned()),
        false => issues.push(format!(
            "systemd-resolved is not active; split-DNS for {} requires systemd-resolved",
            target.domain
        )),
    }

    let symlink_target = fs::read_link("/etc/resolv.conf")
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let resolv_contents = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    if is_resolv_conf_stub_mode(symlink_target.as_deref(), &resolv_contents) {
        notes.push("/etc/resolv.conf uses systemd-resolved stub mode".to_owned());
    } else {
        issues.push(
            "/etc/resolv.conf is not in systemd-resolved stub mode (expected stub-resolv.conf or nameserver 127.0.0.53)".to_owned(),
        );
    }

    let conflicts = check_port_conflicts(target)?;
    let ok = issues.is_empty() && conflicts.is_empty();
    Ok(PreflightReport {
        ok,
        conflicts,
        issues,
        notes,
    })
}

pub(super) fn installed_ca_cert_pem(target: &LocalIngressTarget) -> Option<String> {
    let (deb, rhel, arch, _) = linux_ca_paths(target);
    [deb, rhel, arch]
        .into_iter()
        .find_map(|path| read_ca_pem_if_present(Path::new(&path)))
}

pub(super) fn installed_loopback_ip_and_port(
    domain: &str,
    instance_name: Option<&str>,
) -> Option<(Ipv4Addr, Option<u16>)> {
    super::validate::validate_local_domain(domain).ok()?;
    let slug = match instance_name.filter(|n| *n != "default") {
        Some(s) if super::validate::is_valid_instance_slug(s) => Some(s.to_owned()),
        Some(_) => return None,
        None => None,
    };
    let probe = LocalIngressTarget {
        domain: domain.to_owned(),
        loopback_ip: Ipv4Addr::new(127, 0, 0, 2),
        dns_port: 15352,
        slot: 2,
        instance_name: slug,
    };
    let (_, sock_unit_name, _, _) = linux_unit_names(&probe);
    let mut file = open_nofollow_ro(Path::new(&format!("{SYSTEMD_DIR}/{sock_unit_name}"))).ok()?;
    let mut buf = Vec::new();
    file.by_ref().take(8192).read_to_end(&mut buf).ok()?;
    let contents = String::from_utf8(buf).ok()?;
    parse_linux_socket_loopback_ip(&contents).map(|ip| (ip, None))
}

fn read_ca_pem_if_present(path: &Path) -> Option<String> {
    let mut file = open_nofollow_ro(path).ok()?;
    let mut buf = Vec::new();
    file.by_ref()
        .take(64 * 1024 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > 64 * 1024 {
        return None;
    }
    let text = String::from_utf8(buf).ok()?;
    text.contains("BEGIN CERTIFICATE").then_some(text)
}

pub(super) fn check_port_conflicts(
    target: &LocalIngressTarget,
) -> Result<Vec<PortConflict>, PlatformError> {
    validate_target(target)?;
    let (_, sock_unit, _, _) = linux_unit_names(target);
    let tcp4 = fs::read_to_string("/proc/net/tcp").unwrap_or_default();
    let tcp6 = fs::read_to_string("/proc/net/tcp6").unwrap_or_default();
    let own_active = systemctl_is_active(&sock_unit);
    Ok(parse_proc_net_tcp_conflicts(
        &tcp4,
        &tcp6,
        target.loopback_ip,
        own_active,
    ))
}

pub(super) fn install(spec: &InstallSpec) -> Result<(), PlatformError> {
    validate_install_spec(spec)?;
    let root_spec = RootApplySpec::Install(spec.clone());
    if effective_uid() == 0 {
        apply_root_spec(&root_spec)
    } else {
        elevate_and_apply(&spec.agentic_org_bin, &root_spec, "enable")
    }
}

pub(super) fn uninstall(spec: &UninstallSpec) -> Result<(), PlatformError> {
    validate_uninstall_spec(spec)?;
    let root_spec = RootApplySpec::Uninstall(spec.clone());
    if effective_uid() == 0 {
        apply_root_spec(&root_spec)
    } else {
        let exe = current_executable_path()?;
        elevate_and_apply(&exe, &root_spec, "disable")
    }
}

pub(super) fn apply_root_spec(spec: &RootApplySpec) -> Result<(), PlatformError> {
    if effective_uid() != 0 {
        return Err(PlatformError::Failed(
            "privileged local-ingress apply requires root (euid == 0)".to_owned(),
        ));
    }
    match spec {
        RootApplySpec::Install(install_spec) => apply_install_as_root(install_spec),
        RootApplySpec::Uninstall(uninstall_spec) => apply_uninstall_as_root(uninstall_spec),
    }
}

pub(super) fn status(
    target: &LocalIngressTarget,
    bridge_socket_path: &Path,
) -> Result<PlatformStatus, PlatformError> {
    validate_target(target)?;
    let (dns_unit, sock_unit, svc_unit, _) = linux_unit_names(target);
    let (deb_ca, rhel_ca, arch_ca, ff_ca) = linux_ca_paths(target);
    let dns_unit_path = format!("{SYSTEMD_DIR}/{dns_unit}");
    let sock_unit_path = format!("{SYSTEMD_DIR}/{sock_unit}");
    let svc_unit_path = format!("{SYSTEMD_DIR}/{svc_unit}");

    let dns_unit_exists = Path::new(&dns_unit_path).exists();
    let dns_active = systemctl_is_active(&dns_unit);
    let dns_configured = dns_unit_exists && dns_active;

    let socket_unit_exists = Path::new(&sock_unit_path).exists();
    let service_unit_exists = Path::new(&svc_unit_path).exists();
    let socket_activation_installed = socket_unit_exists && service_unit_exists;
    let socket_activation_active =
        systemctl_is_active(&sock_unit) && systemctl_is_active(&svc_unit);

    let ca_trusted =
        Path::new(&deb_ca).exists() || Path::new(&rhel_ca).exists() || Path::new(&arch_ca).exists();

    let bridge_socket_present = fs::symlink_metadata(bridge_socket_path)
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false);

    let mut detail = Vec::new();
    detail.push(format!(
        "dns_link(unit={dns_unit_exists}, active={dns_active})"
    ));
    detail.push(format!(
        "socket_activation(installed={socket_activation_installed}, active={socket_activation_active})"
    ));
    detail.push(format!("firefox_ca_cert={}", Path::new(&ff_ca).exists()));

    Ok(PlatformStatus {
        dns_configured,
        socket_activation_installed,
        socket_activation_active,
        ca_trusted,
        bridge_socket_present,
        detail,
    })
}

pub(super) fn adopt_activated_listeners() -> Result<ActivatedListeners, PlatformError> {
    let pid_var = std::env::var("LISTEN_PID").map_err(|_| {
        PlatformError::Failed(
            "LISTEN_PID is not set (expected systemd socket activation)".to_owned(),
        )
    })?;
    let expected_pid: u32 = pid_var
        .trim()
        .parse()
        .map_err(|_| PlatformError::Failed("LISTEN_PID is not a valid PID".to_owned()))?;
    if expected_pid != std::process::id() {
        return Err(PlatformError::Failed(format!(
            "LISTEN_PID ({expected_pid}) does not match current PID ({})",
            std::process::id()
        )));
    }
    let fds_var = std::env::var("LISTEN_FDS").map_err(|_| {
        PlatformError::Failed(
            "LISTEN_FDS is not set (expected systemd socket activation)".to_owned(),
        )
    })?;
    let count: usize = fds_var
        .trim()
        .parse()
        .map_err(|_| PlatformError::Failed("LISTEN_FDS is not a valid integer".to_owned()))?;
    if count < 2 {
        return Err(PlatformError::Failed(format!(
            "LISTEN_FDS={count}; expected at least 2 listeners (:443 and :80)"
        )));
    }

    let first = adopt_raw_tcp_listener(SD_LISTEN_FDS_START)?;
    let second = adopt_raw_tcp_listener(SD_LISTEN_FDS_START + 1)?;
    classify_activated_pair(first, second)
}

fn adopt_raw_tcp_listener(raw_fd: RawFd) -> Result<TcpListener, PlatformError> {
    // SAFETY: `raw_fd` is inherited from PID 1 via `LISTEN_FDS` (verified via `LISTEN_PID` and
    // `LISTEN_FDS >= 2`); inspecting and updating its FD_CLOEXEC flag before taking ownership
    // prevents descriptor leakage to any child process.
    let flags = unsafe { libc::fcntl(raw_fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(PlatformError::Failed(format!(
            "activated descriptor {raw_fd} is not open: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: `raw_fd` is open and exclusively inherited by this process.
    if unsafe { libc::fcntl(raw_fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(PlatformError::Failed(format!(
            "failed to set FD_CLOEXEC on activated descriptor {raw_fd}: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: `raw_fd` was validated above as an inherited PID 1 socket descriptor and is
    // uniquely adopted once here.
    let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    rights::tcp_listener(owned).map_err(|err| {
        PlatformError::Failed(format!(
            "activated descriptor {raw_fd} is not a valid TCP listener: {err}"
        ))
    })
}

fn classify_activated_pair(
    first: TcpListener,
    second: TcpListener,
) -> Result<ActivatedListeners, PlatformError> {
    let mut https = None;
    let mut http = None;
    let mut bound_ip: Option<Ipv4Addr> = None;
    for listener in [first, second] {
        let addr = listener.local_addr().map_err(|err| {
            PlatformError::Failed(format!("failed to read activated socket address: {err}"))
        })?;
        let IpAddr::V4(ip) = addr.ip() else {
            return Err(PlatformError::Failed(format!(
                "refusing non-IPv4 activated socket {addr}"
            )));
        };
        let o = ip.octets();
        if !(o[0] == 127 && o[1] == 0 && o[2] == 0 && (2..=254).contains(&o[3])) {
            return Err(PlatformError::Failed(format!(
                "refusing activated socket bound to unexpected IP {addr} (expected 127.0.0.<n>)"
            )));
        }
        if let Some(prev) = bound_ip {
            if prev != ip {
                return Err(PlatformError::Failed(format!(
                    "activated sockets bound to mismatched IPs {prev} and {ip}"
                )));
            }
        } else {
            bound_ip = Some(ip);
        }
        match addr.port() {
            443 if https.is_none() => https = Some(listener),
            80 if http.is_none() => http = Some(listener),
            port => {
                return Err(PlatformError::Failed(format!(
                    "unexpected or duplicate activated listener port {port}"
                )));
            }
        }
    }
    Ok(ActivatedListeners {
        https: https
            .ok_or_else(|| PlatformError::Failed("missing :443 activated listener".to_owned()))?,
        http: http
            .ok_or_else(|| PlatformError::Failed("missing :80 activated listener".to_owned()))?,
    })
}

fn apply_install_as_root(spec: &InstallSpec) -> Result<(), PlatformError> {
    validate_install_spec(spec)?;
    let target = spec.target();
    let (dns_unit_name, sock_unit_name, svc_unit_name, nm_name) = linux_unit_names(&target);
    let dns_unit_path = format!("{SYSTEMD_DIR}/{dns_unit_name}");
    let sock_unit_path = format!("{SYSTEMD_DIR}/{sock_unit_name}");
    let svc_unit_path = format!("{SYSTEMD_DIR}/{svc_unit_name}");
    let nm_conf_path = format!("{NM_CONF_DIR}/{nm_name}");

    let dns_unit = render_linux_dns_link_service(&target);
    let socket_unit = render_linux_socket_unit(&target);
    let service_unit = render_linux_service_unit(spec)?;

    write_root_file(Path::new(&dns_unit_path), dns_unit.as_bytes(), 0o644)?;
    write_root_file(Path::new(&sock_unit_path), socket_unit.as_bytes(), 0o644)?;
    write_root_file(Path::new(&svc_unit_path), service_unit.as_bytes(), 0o644)?;

    if Path::new(NM_CONF_DIR).is_dir() {
        let nm_conf = render_linux_nm_unmanaged_conf(&target);
        write_root_file(Path::new(&nm_conf_path), nm_conf.as_bytes(), 0o644)?;
    }

    install_system_ca(&target, &spec.ca_cert_pem)?;
    install_firefox_ca(&target, &spec.ca_cert_pem)?;

    run_checked("systemctl", &["daemon-reload"])?;
    run_checked("systemctl", &["enable", "--now", &dns_unit_name])?;
    run_checked("systemctl", &["enable", "--now", &sock_unit_name])?;
    run_checked("systemctl", &["enable", "--now", &svc_unit_name])?;
    Ok(())
}

fn apply_uninstall_as_root(spec: &UninstallSpec) -> Result<(), PlatformError> {
    validate_uninstall_spec(spec)?;
    let target = spec.target_for_artifacts();
    let (dns_unit_name, sock_unit_name, svc_unit_name, nm_name) = linux_unit_names(&target);
    let _ = run_capture(
        "systemctl",
        &[
            "disable",
            "--now",
            &svc_unit_name,
            &sock_unit_name,
            &dns_unit_name,
        ],
    );
    remove_if_exists(Path::new(&format!("{SYSTEMD_DIR}/{svc_unit_name}")))?;
    remove_if_exists(Path::new(&format!("{SYSTEMD_DIR}/{sock_unit_name}")))?;
    remove_if_exists(Path::new(&format!("{SYSTEMD_DIR}/{dns_unit_name}")))?;
    remove_if_exists(Path::new(&format!("{NM_CONF_DIR}/{nm_name}")))?;

    let _ = run_capture("systemctl", &["daemon-reload"]);
    if let Some(slot) = spec.slot {
        let link = linux_dns_link(slot);
        let _ = run_capture("resolvectl", &["revert", &link]);
        let _ = run_capture("ip", &["link", "del", &link]);
    }
    let _ = run_capture("resolvectl", &["flush-caches"]);

    uninstall_system_ca(&target)?;
    uninstall_firefox_ca(&target)?;
    safe_remove_bridge_socket(&spec.bridge_socket_path)?;
    Ok(())
}

fn install_system_ca(target: &LocalIngressTarget, ca_cert_pem: &str) -> Result<(), PlatformError> {
    let (deb_ca, rhel_ca, arch_ca, _) = linux_ca_paths(target);
    let mut installed = false;
    if Path::new(DEBIAN_CA_DIR).is_dir() {
        write_root_file(Path::new(&deb_ca), ca_cert_pem.as_bytes(), 0o644)?;
        run_checked("update-ca-certificates", &[])?;
        installed = true;
    } else if Path::new(RHEL_CA_DIR).is_dir() {
        write_root_file(Path::new(&rhel_ca), ca_cert_pem.as_bytes(), 0o644)?;
        run_checked("update-ca-trust", &["extract"])?;
        installed = true;
    } else if Path::new(ARCH_CA_DIR).is_dir() {
        write_root_file(Path::new(&arch_ca), ca_cert_pem.as_bytes(), 0o644)?;
        run_checked("trust", &["extract-compat"])?;
        installed = true;
    }
    if !installed {
        return Err(PlatformError::Failed(
            "no supported Linux CA trust anchor directory found (checked Debian/Ubuntu, RHEL/Fedora, and Arch paths)".to_owned(),
        ));
    }
    Ok(())
}

fn uninstall_system_ca(target: &LocalIngressTarget) -> Result<(), PlatformError> {
    let (deb_ca, rhel_ca, arch_ca, _) = linux_ca_paths(target);
    if Path::new(&deb_ca).exists() {
        remove_if_exists(Path::new(&deb_ca))?;
        let _ = run_capture("update-ca-certificates", &["--fresh"]);
    }
    if Path::new(&rhel_ca).exists() {
        remove_if_exists(Path::new(&rhel_ca))?;
        let _ = run_capture("update-ca-trust", &["extract"]);
    }
    if Path::new(&arch_ca).exists() {
        remove_if_exists(Path::new(&arch_ca))?;
        let _ = run_capture("trust", &["extract-compat"]);
    }
    Ok(())
}

fn install_firefox_ca(target: &LocalIngressTarget, ca_cert_pem: &str) -> Result<(), PlatformError> {
    let (_, _, _, ff_ca) = linux_ca_paths(target);
    fs::create_dir_all(FIREFOX_CERTS_DIR).map_err(|err| {
        PlatformError::Failed(format!("failed to create {FIREFOX_CERTS_DIR}: {err}"))
    })?;
    write_root_file(Path::new(&ff_ca), ca_cert_pem.as_bytes(), 0o644)?;

    let existing = read_bounded_optional(Path::new(FIREFOX_POLICIES_PATH))?;
    let merged = merge_firefox_policies_json(existing.as_deref(), &ff_ca)?;
    fs::create_dir_all(FIREFOX_POLICIES_DIR).map_err(|err| {
        PlatformError::Failed(format!("failed to create {FIREFOX_POLICIES_DIR}: {err}"))
    })?;
    write_root_file(Path::new(FIREFOX_POLICIES_PATH), merged.as_bytes(), 0o644)
}

fn uninstall_firefox_ca(target: &LocalIngressTarget) -> Result<(), PlatformError> {
    let (_, _, _, ff_ca) = linux_ca_paths(target);
    remove_if_exists(Path::new(&ff_ca))?;
    if let Some(existing) = read_bounded_optional(Path::new(FIREFOX_POLICIES_PATH))? {
        if let Some(updated) = remove_from_firefox_policies_json(&existing, &ff_ca)? {
            write_root_file(Path::new(FIREFOX_POLICIES_PATH), updated.as_bytes(), 0o644)?;
        }
    }
    Ok(())
}

fn elevate_and_apply(
    bin: &Path,
    spec: &RootApplySpec,
    cli_action: &str,
) -> Result<(), PlatformError> {
    let canonical_bin = resolve_safe_executable_file(bin).ok_or_else(|| {
        PlatformError::Failed(format!(
            "cannot resolve safe executable path for {}",
            bin.display()
        ))
    })?;
    let fallback_cmd =
        format_headless_fallback_command(&canonical_bin, cli_action, spec.instance_name());

    let has_display = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if !has_display {
        return Err(PlatformError::HeadlessFallbackRequired {
            command: fallback_cmd,
            reason: "no graphical session (DISPLAY/WAYLAND_DISPLAY unset)".to_owned(),
        });
    }

    let Some(pkexec) = find_safe_setuid_root_executable_in_dirs(&SYSTEM_BIN_DIRS, "pkexec") else {
        return Err(PlatformError::HeadlessFallbackRequired {
            command: fallback_cmd,
            reason: "pkexec is not installed".to_owned(),
        });
    };

    let spec_file = TempSpecFile::write(spec)?;
    let output = Command::new(&pkexec)
        .arg(&canonical_bin)
        .args(["domain", "_apply-root", "--spec"])
        .arg(spec_file.path())
        .output()
        .map_err(|err| PlatformError::Failed(format!("failed to launch pkexec: {err}")))?;

    match output.status.code() {
        Some(0) => Ok(()),
        Some(126) => Err(PlatformError::ElevationCancelled),
        Some(127) => Err(PlatformError::HeadlessFallbackRequired {
            command: fallback_cmd,
            reason: "polkit agent unavailable or refused elevation (exit 127)".to_owned(),
        }),
        code => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            Err(PlatformError::Failed(format!(
                "privileged setup exited with {code:?}: {stderr}"
            )))
        }
    }
}

fn current_executable_path() -> Result<PathBuf, PlatformError> {
    std::env::current_exe()
        .map_err(|err| PlatformError::Failed(format!("cannot determine executable path: {err}")))
}

fn write_root_file(path: &Path, bytes: &[u8], mode: u32) -> Result<(), PlatformError> {
    let parent = path
        .parent()
        .ok_or_else(|| PlatformError::Failed(format!("{} has no parent", path.display())))?;
    let name = path
        .file_name()
        .ok_or_else(|| PlatformError::Failed(format!("{} has no filename", path.display())))?
        .to_string_lossy();
    let tmp = parent.join(format!(".{name}.tmp.{}", std::process::id()));
    write_owner_only_file(&tmp, bytes).map_err(|err| {
        PlatformError::Failed(format!(
            "failed to write temporary {}: {err}",
            tmp.display()
        ))
    })?;
    if let Err(err) = fs::set_permissions(&tmp, Permissions::from_mode(mode)) {
        let _ = fs::remove_file(&tmp);
        return Err(PlatformError::Failed(format!(
            "failed to chmod {}: {err}",
            tmp.display()
        )));
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(PlatformError::Failed(format!(
            "failed to publish {}: {err}",
            path.display()
        )));
    }
    Ok(())
}

fn remove_if_exists(path: &Path) -> Result<(), PlatformError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(PlatformError::Failed(format!(
            "failed to remove {}: {err}",
            path.display()
        ))),
    }
}

fn read_bounded_optional(path: &Path) -> Result<Option<String>, PlatformError> {
    let file = match open_nofollow_ro(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(PlatformError::Failed(format!(
                "failed to open {}: {err}",
                path.display()
            )));
        }
    };
    let mut buf = Vec::new();
    file.take(MAX_READ_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|err| {
            PlatformError::Failed(format!("failed to read {}: {err}", path.display()))
        })?;
    if buf.len() as u64 > MAX_READ_BYTES {
        return Err(PlatformError::Failed(format!(
            "{} exceeds maximum allowed size ({MAX_READ_BYTES} bytes)",
            path.display()
        )));
    }
    let text = String::from_utf8(buf)
        .map_err(|_| PlatformError::Failed(format!("{} is not valid UTF-8", path.display())))?;
    Ok(Some(text))
}

fn resolve_system_tool(name: &str) -> Result<PathBuf, PlatformError> {
    find_safe_executable_in_dirs(SYSTEM_BIN_DIRS.into_iter().map(PathBuf::from), name)
        .ok_or_else(|| PlatformError::Failed(format!("required system binary `{name}` not found")))
}

fn run_capture(tool: &str, args: &[&str]) -> Result<String, PlatformError> {
    let bin = resolve_system_tool(tool)?;
    let output = Command::new(&bin)
        .args(args)
        .output()
        .map_err(|err| PlatformError::Failed(format!("failed to execute {tool}: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(PlatformError::Failed(format!(
            "{tool} {:?} exited with {:?}: {stderr}",
            args,
            output.status.code()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_checked(tool: &str, args: &[&str]) -> Result<(), PlatformError> {
    run_capture(tool, args).map(|_| ())
}

fn systemctl_is_active(unit: &str) -> bool {
    let Ok(bin) = resolve_system_tool("systemctl") else {
        return false;
    };
    Command::new(bin)
        .args(["is-active", "--quiet", unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub(super) fn elevation_notice(
    domain: &str,
    enable_cmd: &str,
    disable_cmd: &str,
    timing: ElevationNoticeTiming,
) -> String {
    let lead = match timing {
        ElevationNoticeTiming::BeforeChoice => format!(
            "If you choose https://{domain}, your system will ask for administrator approval next (polkit or sudo)."
        ),
        ElevationNoticeTiming::DirectEnable => {
            "Your system will ask for administrator approval next (polkit or sudo).".to_owned()
        }
    };
    format!(
        "{lead}\n\
         To make https://{domain} work with trusted HTTPS and no port numbers, Agentic Org configures a small local DNS drop-in for {domain}, registers its local HTTPS loopback socket, and trusts a per-instance Local Root CA in your system trust store.\n\
         Administrator approval is needed only once per instance. Agentic Org never sees your password: your OS handles it.\n\
         You can change this later with `{enable_cmd}` or `{disable_cmd}` (and in Settings -> Domains)."
    )
}
