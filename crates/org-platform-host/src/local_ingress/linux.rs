//! GNU/Linux local-ingress OS adapter (ADR-0046, live-verified on Ubuntu 26.04 / systemd 259).
//!
//! - Split-DNS via reboot-persistent dummy link `agentic-dns0` (`169.254.74.20/32`) routed to
//!   `127.0.0.2:5353` for `~agentic-org.internal` ONLY (never touches `/etc/hosts` or global
//!   `resolved.conf.d`).
//! - PID 1 socket activation on `127.0.0.2:443` & `127.0.0.2:80` (NO `BindToDevice=lo`),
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
use std::time::{SystemTime, UNIX_EPOCH};

use org_platform::fs::{
    find_safe_executable_in_dirs, open_nofollow_ro, resolve_safe_executable_file,
    write_owner_only_file,
};
use org_platform::posix::effective_uid;
use org_platform::socket::rights;

use super::render::{
    is_resolv_conf_stub_mode, merge_firefox_policies_json, parse_proc_net_tcp_conflicts,
    parse_systemd_major_version, remove_from_firefox_policies_json, render_linux_dns_link_service,
    render_linux_nm_unmanaged_conf, render_linux_service_unit, render_linux_socket_unit,
    validate_install_spec, LINUX_DNS_LINK, LINUX_FIREFOX_CA_PATH,
};
use super::types::{
    ActivatedListeners, InstallSpec, PlatformError, PlatformStatus, PortConflict, PreflightReport,
    RootApplySpec, UninstallSpec,
};

const MIN_SYSTEMD_VERSION: u32 = 246;
const SD_LISTEN_FDS_START: RawFd = 3;

const DNS_LINK_UNIT_NAME: &str = "agentic-org-dns-link.service";
const SOCKET_UNIT_NAME: &str = "agentic-org-local-ingress.socket";
const SERVICE_UNIT_NAME: &str = "agentic-org-local-ingress.service";

const DNS_LINK_UNIT_PATH: &str = "/etc/systemd/system/agentic-org-dns-link.service";
const SOCKET_UNIT_PATH: &str = "/etc/systemd/system/agentic-org-local-ingress.socket";
const SERVICE_UNIT_PATH: &str = "/etc/systemd/system/agentic-org-local-ingress.service";

const NM_CONF_DIR: &str = "/etc/NetworkManager/conf.d";
const NM_CONF_PATH: &str = "/etc/NetworkManager/conf.d/90-agentic-org-dns.conf";

const DEBIAN_CA_DIR: &str = "/usr/local/share/ca-certificates";
const DEBIAN_CA_PATH: &str = "/usr/local/share/ca-certificates/agentic-org-local-ca.crt";
const RHEL_CA_DIR: &str = "/etc/pki/ca-trust/source/anchors";
const RHEL_CA_PATH: &str = "/etc/pki/ca-trust/source/anchors/agentic-org-local-ca.pem";
const ARCH_CA_DIR: &str = "/etc/ca-certificates/trust-source/anchors";
const ARCH_CA_PATH: &str = "/etc/ca-certificates/trust-source/anchors/agentic-org-local-ca.crt";

const FIREFOX_POLICIES_DIR: &str = "/etc/firefox/policies";
const FIREFOX_CERTS_DIR: &str = "/etc/firefox/policies/certs";
const FIREFOX_POLICIES_PATH: &str = "/etc/firefox/policies/policies.json";

const MAX_READ_BYTES: u64 = 1024 * 1024;
const SYSTEM_BIN_DIRS: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

pub(super) fn preflight() -> Result<PreflightReport, PlatformError> {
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
        false => issues.push(
            "systemd-resolved is not active; split-DNS for agentic-org.internal requires systemd-resolved".to_owned(),
        ),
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

    let conflicts = check_port_conflicts()?;
    let ok = issues.is_empty() && conflicts.is_empty();
    Ok(PreflightReport {
        ok,
        conflicts,
        issues,
        notes,
    })
}

pub(super) fn installed_ca_cert_pem() -> Option<String> {
    for path in [DEBIAN_CA_PATH, RHEL_CA_PATH, ARCH_CA_PATH] {
        if let Ok(mut file) = open_nofollow_ro(Path::new(path)) {
            let mut buf = Vec::new();
            if file
                .by_ref()
                .take(64 * 1024 + 1)
                .read_to_end(&mut buf)
                .is_ok()
                && buf.len() <= 64 * 1024
            {
                if let Ok(text) = String::from_utf8(buf) {
                    if text.contains("BEGIN CERTIFICATE") {
                        return Some(text);
                    }
                }
            }
        }
    }
    None
}

pub(super) fn check_port_conflicts() -> Result<Vec<PortConflict>, PlatformError> {
    let tcp4 = fs::read_to_string("/proc/net/tcp").unwrap_or_default();
    let tcp6 = fs::read_to_string("/proc/net/tcp6").unwrap_or_default();
    let own_active = systemctl_is_active(SOCKET_UNIT_NAME);
    Ok(parse_proc_net_tcp_conflicts(&tcp4, &tcp6, own_active))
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

pub(super) fn status(bridge_socket_path: &Path) -> Result<PlatformStatus, PlatformError> {
    let dns_unit_exists = Path::new(DNS_LINK_UNIT_PATH).exists();
    let dns_active = systemctl_is_active(DNS_LINK_UNIT_NAME);
    let dns_configured = dns_unit_exists && dns_active;

    let socket_unit_exists = Path::new(SOCKET_UNIT_PATH).exists();
    let service_unit_exists = Path::new(SERVICE_UNIT_PATH).exists();
    let socket_activation_installed = socket_unit_exists && service_unit_exists;
    let socket_activation_active =
        systemctl_is_active(SOCKET_UNIT_NAME) && systemctl_is_active(SERVICE_UNIT_NAME);

    let ca_trusted = Path::new(DEBIAN_CA_PATH).exists()
        || Path::new(RHEL_CA_PATH).exists()
        || Path::new(ARCH_CA_PATH).exists();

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
    detail.push(format!(
        "firefox_ca_cert={}",
        Path::new(LINUX_FIREFOX_CA_PATH).exists()
    ));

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
    for listener in [first, second] {
        let addr = listener.local_addr().map_err(|err| {
            PlatformError::Failed(format!("failed to read activated socket address: {err}"))
        })?;
        if addr.ip() != IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)) {
            return Err(PlatformError::Failed(format!(
                "refusing activated socket bound to unexpected IP {addr} (expected 127.0.0.2)"
            )));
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

    let dns_unit = render_linux_dns_link_service();
    let socket_unit = render_linux_socket_unit();
    let service_unit = render_linux_service_unit(spec)?;

    write_root_file(Path::new(DNS_LINK_UNIT_PATH), dns_unit.as_bytes(), 0o644)?;
    write_root_file(Path::new(SOCKET_UNIT_PATH), socket_unit.as_bytes(), 0o644)?;
    write_root_file(Path::new(SERVICE_UNIT_PATH), service_unit.as_bytes(), 0o644)?;

    if Path::new(NM_CONF_DIR).is_dir() {
        let nm_conf = render_linux_nm_unmanaged_conf();
        write_root_file(Path::new(NM_CONF_PATH), nm_conf.as_bytes(), 0o644)?;
    }

    install_system_ca(&spec.ca_cert_pem)?;
    install_firefox_ca(&spec.ca_cert_pem)?;

    run_checked("systemctl", &["daemon-reload"])?;
    run_checked("systemctl", &["enable", "--now", DNS_LINK_UNIT_NAME])?;
    run_checked("systemctl", &["enable", "--now", SOCKET_UNIT_NAME])?;
    run_checked("systemctl", &["enable", "--now", SERVICE_UNIT_NAME])?;
    Ok(())
}

fn apply_uninstall_as_root(spec: &UninstallSpec) -> Result<(), PlatformError> {
    let _ = run_capture(
        "systemctl",
        &[
            "disable",
            "--now",
            SERVICE_UNIT_NAME,
            SOCKET_UNIT_NAME,
            DNS_LINK_UNIT_NAME,
        ],
    );
    remove_if_exists(Path::new(SERVICE_UNIT_PATH))?;
    remove_if_exists(Path::new(SOCKET_UNIT_PATH))?;
    remove_if_exists(Path::new(DNS_LINK_UNIT_PATH))?;
    remove_if_exists(Path::new(NM_CONF_PATH))?;

    let _ = run_capture("systemctl", &["daemon-reload"]);
    let _ = run_capture("resolvectl", &["revert", LINUX_DNS_LINK]);
    let _ = run_capture("ip", &["link", "del", LINUX_DNS_LINK]);
    let _ = run_capture("resolvectl", &["flush-caches"]);

    uninstall_system_ca()?;
    uninstall_firefox_ca()?;

    if let Ok(meta) = fs::symlink_metadata(&spec.bridge_socket_path) {
        if meta.file_type().is_socket() {
            let _ = fs::remove_file(&spec.bridge_socket_path);
        }
    }
    Ok(())
}

fn install_system_ca(ca_cert_pem: &str) -> Result<(), PlatformError> {
    let mut installed = false;
    if Path::new(DEBIAN_CA_DIR).is_dir() {
        write_root_file(Path::new(DEBIAN_CA_PATH), ca_cert_pem.as_bytes(), 0o644)?;
        run_checked("update-ca-certificates", &[])?;
        installed = true;
    } else if Path::new(RHEL_CA_DIR).is_dir() {
        write_root_file(Path::new(RHEL_CA_PATH), ca_cert_pem.as_bytes(), 0o644)?;
        run_checked("update-ca-trust", &["extract"])?;
        installed = true;
    } else if Path::new(ARCH_CA_DIR).is_dir() {
        write_root_file(Path::new(ARCH_CA_PATH), ca_cert_pem.as_bytes(), 0o644)?;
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
    if Path::new(DEBIAN_CA_PATH).exists() {
        remove_if_exists(Path::new(DEBIAN_CA_PATH))?;
        let _ = run_capture("update-ca-certificates", &["--fresh"]);
    }
    if Path::new(RHEL_CA_PATH).exists() {
        remove_if_exists(Path::new(RHEL_CA_PATH))?;
        let _ = run_capture("update-ca-trust", &["extract"]);
    }
    if Path::new(ARCH_CA_PATH).exists() {
        remove_if_exists(Path::new(ARCH_CA_PATH))?;
        let _ = run_capture("trust", &["extract-compat"]);
    }
    Ok(())
}

fn install_firefox_ca(ca_cert_pem: &str) -> Result<(), PlatformError> {
    fs::create_dir_all(FIREFOX_CERTS_DIR).map_err(|err| {
        PlatformError::Failed(format!("failed to create {FIREFOX_CERTS_DIR}: {err}"))
    })?;
    write_root_file(
        Path::new(LINUX_FIREFOX_CA_PATH),
        ca_cert_pem.as_bytes(),
        0o644,
    )?;

    let existing = read_bounded_optional(Path::new(FIREFOX_POLICIES_PATH))?;
    let merged = merge_firefox_policies_json(existing.as_deref(), LINUX_FIREFOX_CA_PATH)?;
    fs::create_dir_all(FIREFOX_POLICIES_DIR).map_err(|err| {
        PlatformError::Failed(format!("failed to create {FIREFOX_POLICIES_DIR}: {err}"))
    })?;
    write_root_file(Path::new(FIREFOX_POLICIES_PATH), merged.as_bytes(), 0o644)
}

fn uninstall_firefox_ca() -> Result<(), PlatformError> {
    remove_if_exists(Path::new(LINUX_FIREFOX_CA_PATH))?;
    if let Some(existing) = read_bounded_optional(Path::new(FIREFOX_POLICIES_PATH))? {
        if let Some(updated) = remove_from_firefox_policies_json(&existing, LINUX_FIREFOX_CA_PATH)?
        {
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
    let fallback_cmd = format!("sudo {} domain {cli_action}", canonical_bin.display());

    let has_display = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if !has_display {
        return Err(PlatformError::HeadlessFallbackRequired {
            command: fallback_cmd,
            reason: "no graphical session (DISPLAY/WAYLAND_DISPLAY unset)".to_owned(),
        });
    }

    let Some(pkexec) =
        find_safe_executable_in_dirs(SYSTEM_BIN_DIRS.into_iter().map(PathBuf::from), "pkexec")
    else {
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

struct TempSpecFile(PathBuf);

impl TempSpecFile {
    fn write(spec: &RootApplySpec) -> Result<Self, PlatformError> {
        let json = serde_json::to_vec(spec)
            .map_err(|err| PlatformError::Failed(format!("serialize root spec: {err}")))?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "agentic-org-apply-{}-{nanos}.json",
            std::process::id()
        ));
        write_owner_only_file(&path, &json).map_err(|err| {
            PlatformError::Failed(format!("failed to write temporary root spec: {err}"))
        })?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempSpecFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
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
