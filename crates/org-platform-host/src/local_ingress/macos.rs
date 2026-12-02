//! macOS local-ingress OS adapter (ADR-0046).
//!
//! - Split-DNS via `/etc/resolver/agentic-org.internal` (`nameserver 127.0.0.2`, `port 5353`).
//! - Serialized boot LaunchDaemon (`/Library/LaunchDaemons/com.agentic-org.local-ingress-boot.plist`)
//!   adds `lo0 alias 127.0.0.2 up` BEFORE bootstrapping the socket-activated plist stored outside
//!   `/Library/LaunchDaemons` (`/Library/Application Support/agentic-org/com.agentic-org.local-ingress.plist`).
//! - Adopts launchd sockets `"https"` (`:443`) and `"http"` (`:80`) via `launch_activate_socket`.
//! - System Keychain CA trust via `/usr/bin/security add-trusted-cert -d -r trustRoot`.
//! - Elevation via static `/usr/bin/osascript` passing `[bin, spec_path]` through `on run argv`
//!   (ZERO untrusted string interpolation into AppleScript) or `HeadlessFallbackRequired`.

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::CString;
use std::fs::{self, Permissions};
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

use org_platform::fs::{resolve_safe_executable_file, write_owner_only_file};
use org_platform::posix::effective_uid;
use org_platform::socket::rights;

use super::render::{
    render_macos_boot_plist, render_macos_resolver, render_macos_socket_plist,
    validate_install_spec, MACOS_BOOT_PLIST_PATH, MACOS_CA_PEM_PATH, MACOS_RESOLVER_PATH,
    MACOS_SOCKET_PLIST_PATH, MACOS_SUPPORT_DIR,
};
use super::types::{
    ActivatedListeners, InstallSpec, PlatformError, PlatformStatus, PortConflict, PreflightReport,
    RootApplySpec, UninstallSpec,
};

const BOOT_LABEL: &str = "com.agentic-org.local-ingress-boot";
const SOCKET_LABEL: &str = "com.agentic-org.local-ingress";

const OSASCRIPT_ELEVATE_SCRIPT: &str = r#"on run argv
set binPath to item 1 of argv
set specPath to item 2 of argv
do shell script (quoted form of binPath) & " domain _apply-root --spec " & (quoted form of specPath) with administrator privileges
end run"#;

extern "C" {
    fn launch_activate_socket(
        name: *const libc::c_char,
        fds: *mut *mut libc::c_int,
        cnt: *mut usize,
    ) -> libc::c_int;
}

pub(super) fn preflight() -> Result<PreflightReport, PlatformError> {
    let mut issues = Vec::new();
    let mut notes = Vec::new();
    for tool in ["/sbin/ifconfig", "/bin/launchctl", "/usr/bin/security"] {
        if !Path::new(tool).exists() {
            issues.push(format!("required macOS tool missing: {tool}"));
        }
    }
    let conflicts = check_port_conflicts()?;
    if issues.is_empty() {
        notes.push("macOS launchd, ifconfig, and security CLI available".to_owned());
    }
    let ok = issues.is_empty() && conflicts.is_empty();
    Ok(PreflightReport {
        ok,
        conflicts,
        issues,
        notes,
    })
}

pub(super) fn installed_ca_cert_pem() -> Option<String> {
    use std::io::Read;
    let file = org_platform::fs::open_nofollow_ro(Path::new(MACOS_CA_PEM_PATH)).ok()?;
    let mut buf = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut buf).ok()?;
    if buf.len() > 64 * 1024 {
        return None;
    }
    let text = String::from_utf8(buf).ok()?;
    text.contains("BEGIN CERTIFICATE").then_some(text)
}

pub(super) fn check_port_conflicts() -> Result<Vec<PortConflict>, PlatformError> {
    // Use lsof when available to detect wildcard IPv4/IPv6 listeners on :443 or :80.
    let Ok(output) = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-iTCP:80,443", "-sTCP:LISTEN"])
        .output()
    else {
        return Ok(Vec::new());
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut conflicts = Vec::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(name_field) = fields.get(8) else {
            continue;
        };
        for port in [443u16, 80u16] {
            let wildcard = format!("*:{port}");
            if *name_field == wildcard {
                conflicts.push(PortConflict {
                    port,
                    address: wildcard,
                    detail: format!(
                        "wildcard listener ({}) conflicts with 127.0.0.2:{port}",
                        fields.first().copied().unwrap_or("unknown")
                    ),
                });
            }
        }
    }
    Ok(conflicts)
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
        let exe = std::env::current_exe().map_err(|err| {
            PlatformError::Failed(format!("cannot determine executable path: {err}"))
        })?;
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
    let dns_configured = Path::new(MACOS_RESOLVER_PATH).exists();
    let socket_activation_installed =
        Path::new(MACOS_BOOT_PLIST_PATH).exists() && Path::new(MACOS_SOCKET_PLIST_PATH).exists();
    let socket_activation_active = launchctl_job_loaded(SOCKET_LABEL);
    let ca_trusted = Path::new(MACOS_CA_PEM_PATH).exists();
    let bridge_socket_present = fs::symlink_metadata(bridge_socket_path)
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false);

    Ok(PlatformStatus {
        dns_configured,
        socket_activation_installed,
        socket_activation_active,
        ca_trusted,
        bridge_socket_present,
        detail: vec![
            format!("resolver={dns_configured}"),
            format!("socket_job_loaded={socket_activation_active}"),
        ],
    })
}

pub(super) fn adopt_activated_listeners() -> Result<ActivatedListeners, PlatformError> {
    let https = activate_launchd_socket("https", 443)?;
    let http = activate_launchd_socket("http", 80)?;
    Ok(ActivatedListeners { https, http })
}

fn activate_launchd_socket(name: &str, expected_port: u16) -> Result<TcpListener, PlatformError> {
    let cname = CString::new(name)
        .map_err(|_| PlatformError::Failed("invalid launchd socket name".to_owned()))?;
    let mut fds: *mut libc::c_int = ptr::null_mut();
    let mut cnt: usize = 0;
    // SAFETY: `cname` is NUL-terminated; `fds` and `cnt` are valid out-pointers. On success
    // launchd allocates `fds` with malloc and we free it via `libc::free` below.
    let rc = unsafe { launch_activate_socket(cname.as_ptr(), &mut fds, &mut cnt) };
    if rc != 0 {
        return Err(PlatformError::Failed(format!(
            "launch_activate_socket({name}) failed with errno {rc}"
        )));
    }
    if fds.is_null() || cnt == 0 {
        if !fds.is_null() {
            // SAFETY: allocated by launch_activate_socket.
            unsafe { libc::free(fds.cast()) };
        }
        return Err(PlatformError::Failed(format!(
            "launch_activate_socket({name}) returned no descriptors"
        )));
    }
    // SAFETY: `fds` points to `cnt` initialized `c_int` descriptors allocated by launchd.
    let slice = unsafe { std::slice::from_raw_parts(fds, cnt) };
    let adopted = slice[0];
    // Close any unexpected duplicate descriptors before freeing the buffer.
    for &extra in &slice[1..] {
        // SAFETY: closing excess descriptors returned by launchd.
        unsafe { libc::close(extra) };
    }
    // SAFETY: `fds` was allocated by `launch_activate_socket`.
    unsafe { libc::free(fds.cast()) };

    // SAFETY: `adopted` is uniquely owned here; set FD_CLOEXEC before adopting into OwnedFd.
    let flags = unsafe { libc::fcntl(adopted, libc::F_GETFD) };
    if flags < 0 || unsafe { libc::fcntl(adopted, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        // SAFETY: close failed descriptor.
        unsafe { libc::close(adopted) };
        return Err(PlatformError::Failed(format!(
            "failed to set FD_CLOEXEC on launchd socket {name}"
        )));
    }
    // SAFETY: `adopted` is a valid, uniquely owned, CLOEXEC descriptor.
    let owned = unsafe { OwnedFd::from_raw_fd(adopted as RawFd) };
    let listener = rights::tcp_listener(owned).map_err(|err| {
        PlatformError::Failed(format!(
            "launchd socket {name} is not a TCP listener: {err}"
        ))
    })?;
    let addr = listener.local_addr().map_err(|err| {
        PlatformError::Failed(format!("failed to inspect launchd socket {name}: {err}"))
    })?;
    if addr.ip() != IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)) || addr.port() != expected_port {
        return Err(PlatformError::Failed(format!(
            "launchd socket {name} bound to {addr}, expected 127.0.0.2:{expected_port}"
        )));
    }
    Ok(listener)
}

fn apply_install_as_root(spec: &InstallSpec) -> Result<(), PlatformError> {
    validate_install_spec(spec)?;

    fs::create_dir_all("/etc/resolver")
        .map_err(|err| PlatformError::Failed(format!("create /etc/resolver: {err}")))?;
    write_root_file(
        Path::new(MACOS_RESOLVER_PATH),
        render_macos_resolver().as_bytes(),
        0o644,
    )?;

    fs::create_dir_all(MACOS_SUPPORT_DIR)
        .map_err(|err| PlatformError::Failed(format!("create {MACOS_SUPPORT_DIR}: {err}")))?;
    write_root_file(
        Path::new(MACOS_CA_PEM_PATH),
        spec.ca_cert_pem.as_bytes(),
        0o644,
    )?;
    run_checked(
        "/usr/bin/security",
        &[
            "add-trusted-cert",
            "-d",
            "-r",
            "trustRoot",
            "-k",
            "/Library/Keychains/System.keychain",
            MACOS_CA_PEM_PATH,
        ],
    )?;

    let socket_plist = render_macos_socket_plist(spec)?;
    let boot_plist = render_macos_boot_plist();
    write_root_file(
        Path::new(MACOS_SOCKET_PLIST_PATH),
        socket_plist.as_bytes(),
        0o644,
    )?;
    write_root_file(
        Path::new(MACOS_BOOT_PLIST_PATH),
        boot_plist.as_bytes(),
        0o644,
    )?;

    run_checked("/sbin/ifconfig", &["lo0", "alias", "127.0.0.2", "up"])?;
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{SOCKET_LABEL}")])
        .output();
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{BOOT_LABEL}")])
        .output();
    run_checked(
        "/bin/launchctl",
        &["bootstrap", "system", MACOS_BOOT_PLIST_PATH],
    )?;
    Ok(())
}

fn apply_uninstall_as_root(spec: &UninstallSpec) -> Result<(), PlatformError> {
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{SOCKET_LABEL}")])
        .output();
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{BOOT_LABEL}")])
        .output();
    remove_if_exists(Path::new(MACOS_BOOT_PLIST_PATH))?;
    remove_if_exists(Path::new(MACOS_SOCKET_PLIST_PATH))?;
    remove_if_exists(Path::new(MACOS_RESOLVER_PATH))?;

    if Path::new(MACOS_CA_PEM_PATH).exists() {
        let _ = Command::new("/usr/bin/security")
            .args(["remove-trusted-cert", "-d", MACOS_CA_PEM_PATH])
            .output();
        remove_if_exists(Path::new(MACOS_CA_PEM_PATH))?;
    }
    let _ = Command::new("/sbin/ifconfig")
        .args(["lo0", "-alias", "127.0.0.2"])
        .output();
    if let Ok(meta) = fs::symlink_metadata(&spec.bridge_socket_path) {
        if meta.file_type().is_socket() {
            let _ = fs::remove_file(&spec.bridge_socket_path);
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

    if !has_aqua_session() {
        return Err(PlatformError::HeadlessFallbackRequired {
            command: fallback_cmd,
            reason: "no interactive macOS Aqua GUI session available".to_owned(),
        });
    }

    let spec_file = TempSpecFile::write(spec)?;
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", OSASCRIPT_ELEVATE_SCRIPT, "--"])
        .arg(&canonical_bin)
        .arg(spec_file.path())
        .output()
        .map_err(|err| PlatformError::Failed(format!("failed to invoke osascript: {err}")))?;

    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("(-128)") || stderr.contains("User canceled") {
        return Err(PlatformError::ElevationCancelled);
    }
    Err(PlatformError::Failed(format!(
        "macOS privilege elevation failed: {}",
        stderr.trim()
    )))
}

fn has_aqua_session() -> bool {
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        return false;
    }
    Command::new("/bin/launchctl")
        .arg("managername")
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "Aqua")
        .unwrap_or(false)
}

fn launchctl_job_loaded(label: &str) -> bool {
    Command::new("/bin/launchctl")
        .args(["print", &format!("system/{label}")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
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

fn run_checked(bin: &str, args: &[&str]) -> Result<(), PlatformError> {
    let output = Command::new(bin)
        .args(args)
        .output()
        .map_err(|err| PlatformError::Failed(format!("failed to run {bin}: {err}")))?;
    if !output.status.success() {
        return Err(PlatformError::Failed(format!(
            "{bin} {:?} exited with {:?}: {}",
            args,
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}
