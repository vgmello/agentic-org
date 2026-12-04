//! GNU/Linux shared machine-wide local-ingress OS adapter (ADR-0047).
//!
//! - Single split-DNS unmanaged dummy link `agentic-dns0` (`169.254.74.20/32`) routed to
//!   `127.0.0.2:<dns_port>` for `~<base_domain>` ONLY (never touches `/etc/hosts` or global
//!   `resolved.conf.d`).
//! - Single PID 1 socket unit on `127.0.0.2:443`, `127.0.0.2:80`, and UDP `127.0.0.2:<dns_port>`
//!   (NO `BindToDevice=lo`), launching unprivileged `agentic-org domain _router --state-dir <path>`.
//! - System trust store (Debian/Ubuntu, RHEL/Fedora, Arch) + Firefox Snap `policies.json` merge.
//! - Elevation: direct when `euid == 0`, `pkexec` when graphical session is present, or
//!   `HeadlessFallbackRequired` with copyable `sudo` command otherwise.

#![deny(unsafe_op_in_unsafe_fn)]

use std::fs::{self, Permissions};
use std::io::Read;
use std::net::{IpAddr, TcpListener, UdpSocket};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use org_platform::fs::{
    find_safe_executable_in_dirs, find_safe_setuid_root_executable_in_dirs, open_nofollow_ro,
    resolve_safe_executable_file, write_owner_only_file,
};
use org_platform::posix::{account_by_name, effective_uid};
use org_platform::socket::rights;

use super::render::{
    format_headless_fallback_command, is_resolv_conf_stub_mode, merge_firefox_policies_json,
    parse_linux_service_user, parse_proc_net_tcp_conflicts, parse_systemd_major_version,
    remove_from_firefox_policies_json, render_linux_dns_link_service,
    render_linux_nm_unmanaged_conf, render_linux_service_unit, render_linux_socket_unit,
    validate_install_spec, validate_target, validate_uninstall_spec, LINUX_CA_STEM, LINUX_DNS_LINK,
    LINUX_DNS_UNIT, LINUX_NM_CONF, LINUX_SERVICE_UNIT, LINUX_SOCKET_UNIT, MACHINE_LOOPBACK_IP,
};
use super::spec_file::{verified_state_dir_owner_uid, TempSpecFile};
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

fn linux_ca_paths() -> (String, String, String, String) {
    (
        format!("{DEBIAN_CA_DIR}/{LINUX_CA_STEM}.crt"),
        format!("{RHEL_CA_DIR}/{LINUX_CA_STEM}.pem"),
        format!("{ARCH_CA_DIR}/{LINUX_CA_STEM}.crt"),
        format!("{FIREFOX_CERTS_DIR}/{LINUX_CA_STEM}.pem"),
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

pub(super) fn installed_ca_cert_pem(_target: &LocalIngressTarget) -> Option<String> {
    let (deb, rhel, arch, _) = linux_ca_paths();
    [deb, rhel, arch]
        .into_iter()
        .find_map(|path| read_ca_pem_if_present(Path::new(&path)))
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
    let tcp4 = fs::read_to_string("/proc/net/tcp").unwrap_or_default();
    let tcp6 = fs::read_to_string("/proc/net/tcp6").unwrap_or_default();
    let own_active = systemctl_is_active(LINUX_SOCKET_UNIT);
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
        elevate_and_apply(&exe, &root_spec, "uninstall-router")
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
    _state_dir: &Path,
) -> Result<PlatformStatus, PlatformError> {
    validate_target(target)?;
    let (deb_ca, rhel_ca, arch_ca, ff_ca) = linux_ca_paths();
    let dns_unit_path = format!("{SYSTEMD_DIR}/{LINUX_DNS_UNIT}");
    let sock_unit_path = format!("{SYSTEMD_DIR}/{LINUX_SOCKET_UNIT}");
    let svc_unit_path = format!("{SYSTEMD_DIR}/{LINUX_SERVICE_UNIT}");

    let dns_unit_exists = Path::new(&dns_unit_path).exists();
    let dns_active = systemctl_is_active(LINUX_DNS_UNIT);
    let dns_configured = dns_unit_exists && dns_active;

    let socket_unit_exists = Path::new(&sock_unit_path).exists();
    let service_unit_exists = Path::new(&svc_unit_path).exists();
    let socket_activation_installed = socket_unit_exists && service_unit_exists;
    let socket_activation_active = systemctl_is_active(LINUX_SOCKET_UNIT);
    let router_running = systemctl_is_active(LINUX_SERVICE_UNIT);

    let ca_trusted =
        Path::new(&deb_ca).exists() || Path::new(&rhel_ca).exists() || Path::new(&arch_ca).exists();

    let detail = vec![
        format!("dns_link(unit={dns_unit_exists}, active={dns_active})"),
        format!(
            "socket_activation(installed={socket_activation_installed}, active={socket_activation_active}, router_running={router_running})"
        ),
        format!("firefox_ca_cert={}", Path::new(&ff_ca).exists()),
    ];

    Ok(PlatformStatus {
        dns_configured,
        socket_activation_installed,
        socket_activation_active,
        ca_trusted,
        router_running,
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
    if !(2..=3).contains(&count) {
        return Err(PlatformError::Failed(format!(
            "LISTEN_FDS={count}; expected 2 or 3 listeners (:443, :80, optional UDP DNS)"
        )));
    }

    let mut https: Option<TcpListener> = None;
    let mut http: Option<TcpListener> = None;
    let mut dns: Option<UdpSocket> = None;

    for offset in 0..count {
        let raw_fd = SD_LISTEN_FDS_START + offset as RawFd;
        let (owned, sock_type) = adopt_raw_fd_with_type(raw_fd)?;
        match sock_type {
            libc::SOCK_STREAM => {
                let listener = rights::tcp_listener(owned).map_err(|err| {
                    PlatformError::Failed(format!(
                        "activated descriptor {raw_fd} is not a valid TCP listener: {err}"
                    ))
                })?;
                let addr = listener.local_addr().map_err(|err| {
                    PlatformError::Failed(format!(
                        "failed to read activated TCP socket address: {err}"
                    ))
                })?;
                verify_machine_loopback_ip(addr.ip())?;
                match addr.port() {
                    443 if https.is_none() => https = Some(listener),
                    80 if http.is_none() => http = Some(listener),
                    port => {
                        return Err(PlatformError::Failed(format!(
                            "unexpected or duplicate activated TCP listener port {port}"
                        )));
                    }
                }
            }
            libc::SOCK_DGRAM => {
                if dns.is_some() {
                    return Err(PlatformError::Failed(
                        "duplicate activated UDP DNS listener".to_owned(),
                    ));
                }
                let udp = adopt_udp_socket(owned)?;
                let addr = udp.local_addr().map_err(|err| {
                    PlatformError::Failed(format!(
                        "failed to read activated UDP socket address: {err}"
                    ))
                })?;
                verify_machine_loopback_ip(addr.ip())?;
                if addr.port() == 0 {
                    return Err(PlatformError::Failed(
                        "activated UDP DNS socket has zero port".to_owned(),
                    ));
                }
                dns = Some(udp);
            }
            other => {
                return Err(PlatformError::Failed(format!(
                    "unexpected activated socket type {other} on fd {raw_fd}"
                )));
            }
        }
    }

    Ok(ActivatedListeners {
        https: https
            .ok_or_else(|| PlatformError::Failed("missing :443 activated listener".to_owned()))?,
        http: http
            .ok_or_else(|| PlatformError::Failed("missing :80 activated listener".to_owned()))?,
        dns,
    })
}

fn adopt_raw_fd_with_type(raw_fd: RawFd) -> Result<(OwnedFd, libc::c_int), PlatformError> {
    // SAFETY: `raw_fd` is inherited from PID 1 via `LISTEN_FDS` (verified via `LISTEN_PID` and
    // `LISTEN_FDS in 2..=3`); setting `FD_CLOEXEC` before adoption prevents child FD leakage.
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
    let mut sock_type: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `raw_fd` is open; `sock_type` and `len` are valid stack pointers for `getsockopt`.
    let rc = unsafe {
        libc::getsockopt(
            raw_fd,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut sock_type as *mut libc::c_int).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(PlatformError::Failed(format!(
            "activated descriptor {raw_fd} is not a socket: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: `raw_fd` was validated above as an inherited PID 1 socket descriptor and is
    // uniquely adopted once here.
    let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    Ok((owned, sock_type))
}

fn adopt_udp_socket(owned: OwnedFd) -> Result<UdpSocket, PlatformError> {
    Ok(UdpSocket::from(owned))
}

fn verify_machine_loopback_ip(ip: IpAddr) -> Result<(), PlatformError> {
    if ip != IpAddr::V4(MACHINE_LOOPBACK_IP) {
        return Err(PlatformError::Failed(format!(
            "refusing activated socket bound to unexpected IP {ip} (expected {MACHINE_LOOPBACK_IP})"
        )));
    }
    Ok(())
}

fn apply_install_as_root(spec: &InstallSpec) -> Result<(), PlatformError> {
    validate_install_spec(spec)?;
    let target = spec.target();
    let dns_unit_path = format!("{SYSTEMD_DIR}/{LINUX_DNS_UNIT}");
    let sock_unit_path = format!("{SYSTEMD_DIR}/{LINUX_SOCKET_UNIT}");
    let svc_unit_path = format!("{SYSTEMD_DIR}/{LINUX_SERVICE_UNIT}");
    let nm_conf_path = format!("{NM_CONF_DIR}/{LINUX_NM_CONF}");

    // Single-OS-user ownership check: refuse to silently overwrite another OS user's machine router.
    if let Some(existing) = read_bounded_optional(Path::new(&svc_unit_path))? {
        if let Some(owner) = parse_linux_service_user(&existing) {
            if owner != spec.target_user {
                return Err(PlatformError::Failed(format!(
                    "shared machine local-ingress router is already owned by OS user `{owner}`; \
                     have `{owner}` run `agentic-org domain uninstall-router` first"
                )));
            }
        }
    }

    let dns_unit = render_linux_dns_link_service(&target);
    let socket_unit = render_linux_socket_unit(&target);
    let service_unit = render_linux_service_unit(spec)?;

    write_root_file(Path::new(&dns_unit_path), dns_unit.as_bytes(), 0o644)?;
    write_root_file(Path::new(&sock_unit_path), socket_unit.as_bytes(), 0o644)?;
    write_root_file(Path::new(&svc_unit_path), service_unit.as_bytes(), 0o644)?;

    if Path::new(NM_CONF_DIR).is_dir() {
        let nm_conf = render_linux_nm_unmanaged_conf();
        write_root_file(Path::new(&nm_conf_path), nm_conf.as_bytes(), 0o644)?;
    }

    install_system_ca(&spec.ca_cert_pem)?;
    install_firefox_ca(&spec.ca_cert_pem)?;

    run_checked("systemctl", &["daemon-reload"])?;
    run_checked("systemctl", &["enable", "--now", LINUX_DNS_UNIT])?;
    run_checked("systemctl", &["enable", "--now", LINUX_SOCKET_UNIT])?;
    run_checked("systemctl", &["enable", "--now", LINUX_SERVICE_UNIT])?;
    Ok(())
}

fn apply_uninstall_as_root(spec: &UninstallSpec) -> Result<(), PlatformError> {
    validate_uninstall_spec(spec)?;
    let svc_unit_path = format!("{SYSTEMD_DIR}/{LINUX_SERVICE_UNIT}");
    if let (Some(req_uid), Some(existing)) = (
        verified_state_dir_owner_uid(&spec.state_dir)?,
        read_bounded_optional(Path::new(&svc_unit_path))?,
    ) {
        if let Some(owner) = parse_linux_service_user(&existing) {
            let owner_uid = std::ffi::CString::new(owner.as_str())
                .ok()
                .and_then(|c| account_by_name(&c).ok().flatten())
                .and_then(|e| (e.uid != 0).then_some(e.uid));
            if owner_uid != Some(req_uid) {
                return Err(PlatformError::Failed(format!(
                    "shared machine local-ingress router is owned by OS user `{owner}`; \
                     refusing uninstall by another account (uid {req_uid})"
                )));
            }
        }
    }
    let _ = run_capture(
        "systemctl",
        &[
            "disable",
            "--now",
            LINUX_SERVICE_UNIT,
            LINUX_SOCKET_UNIT,
            LINUX_DNS_UNIT,
        ],
    );
    remove_if_exists(Path::new(&format!("{SYSTEMD_DIR}/{LINUX_SERVICE_UNIT}")))?;
    remove_if_exists(Path::new(&format!("{SYSTEMD_DIR}/{LINUX_SOCKET_UNIT}")))?;
    remove_if_exists(Path::new(&format!("{SYSTEMD_DIR}/{LINUX_DNS_UNIT}")))?;
    remove_if_exists(Path::new(&format!("{NM_CONF_DIR}/{LINUX_NM_CONF}")))?;

    let _ = run_capture("systemctl", &["daemon-reload"]);
    let _ = run_capture("resolvectl", &["revert", LINUX_DNS_LINK]);
    let _ = run_capture("ip", &["link", "del", LINUX_DNS_LINK]);
    let _ = run_capture("resolvectl", &["flush-caches"]);

    uninstall_system_ca()?;
    uninstall_firefox_ca()?;
    Ok(())
}

fn install_system_ca(ca_cert_pem: &str) -> Result<(), PlatformError> {
    let (deb_ca, rhel_ca, arch_ca, _) = linux_ca_paths();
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

fn uninstall_system_ca() -> Result<(), PlatformError> {
    let (deb_ca, rhel_ca, arch_ca, _) = linux_ca_paths();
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

fn install_firefox_ca(ca_cert_pem: &str) -> Result<(), PlatformError> {
    let (_, _, _, ff_ca) = linux_ca_paths();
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

fn uninstall_firefox_ca() -> Result<(), PlatformError> {
    let (_, _, _, ff_ca) = linux_ca_paths();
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
    let fallback_cmd = format_headless_fallback_command(&canonical_bin, cli_action);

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
         To make https://{domain} work with trusted HTTPS and no port numbers, Agentic Org configures one shared local router on 127.0.0.2 (split-DNS for agentic-org.internal, local HTTPS socket, and one Machine Local Root CA in your system trust store).\n\
         Administrator approval is needed only once per machine — additional HQs register with zero admin prompts. Agentic Org never sees your password: your OS handles it.\n\
         You can change this later with `{enable_cmd}` or `{disable_cmd}` (and in Settings -> Domains; remove the shared router with `agentic-org domain uninstall-router`)."
    )
}
