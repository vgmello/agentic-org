//! macOS shared machine-wide local-ingress OS adapter (ADR-0047).
//!
//! - Single `/etc/resolver/agentic-org.internal` (`nameserver 127.0.0.2`, `port <dns_port>`).
//! - Single boot LaunchDaemon adds `lo0 alias 127.0.0.2 up` BEFORE bootstrapping the persistent
//!   router plist (`com.agentic-org.local-ingress`) with PID 1 socket activation for TCP `:443`,
//!   TCP `:80`, and UDP `:<dns_port>`.
//! - System Keychain Machine Local Root CA trust runs FIRST so cancelling prompt #2 leaves zero
//!   stray `/etc/resolver` or launchd artifacts behind.

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::CString;
use std::fs::{self, Permissions};
use std::io::Read;
use std::net::{IpAddr, TcpListener, UdpSocket};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::ptr;

use org_platform::fs::{open_nofollow_ro, write_owner_only_file};
use org_platform::posix::{account_by_name, effective_uid};
use org_platform::socket::rights;

use super::macos_elevate::{elevate_and_apply, has_aqua_session};
use super::render::{
    macos_resolver_path, parse_macos_lsof_conflicts, parse_macos_plist_user, pem_cert_sha1_hex,
    render_macos_boot_plist, render_macos_resolver, render_macos_socket_plist,
    validate_install_spec, validate_target, validate_uninstall_spec, MACHINE_LOOPBACK_IP,
    MACOS_BOOT_LABEL, MACOS_BOOT_PLIST_PATH, MACOS_CA_PEM_PATH, MACOS_ROUTER_LABEL,
    MACOS_SOCKET_PLIST_PATH, MACOS_SUPPORT_DIR,
};
use super::spec_file::verified_state_dir_owner_uid;
use super::types::{
    ActivatedListeners, ElevationNoticeTiming, InstallSpec, LocalIngressTarget, PlatformError,
    PlatformStatus, PortConflict, PreflightReport, RootApplySpec, UninstallSpec,
};

const MAX_READ_BYTES: u64 = 64 * 1024;

extern "C" {
    fn launch_activate_socket(
        name: *const libc::c_char,
        fds: *mut *mut libc::c_int,
        cnt: *mut usize,
    ) -> libc::c_int;
}

pub(super) fn preflight(target: &LocalIngressTarget) -> Result<PreflightReport, PlatformError> {
    validate_target(target)?;
    let mut issues = Vec::new();
    let mut notes = Vec::new();
    for tool in ["/sbin/ifconfig", "/bin/launchctl", "/usr/bin/security"] {
        if !Path::new(tool).exists() {
            issues.push(format!("required macOS tool missing: {tool}"));
        }
    }
    let conflicts = check_port_conflicts(target)?;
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

pub(super) fn installed_ca_cert_pem(_target: &LocalIngressTarget) -> Option<String> {
    let text = read_bounded_optional(Path::new(MACOS_CA_PEM_PATH))?;
    text.contains("BEGIN CERTIFICATE").then_some(text)
}

pub(super) fn check_port_conflicts(
    target: &LocalIngressTarget,
) -> Result<Vec<PortConflict>, PlatformError> {
    validate_target(target)?;
    let Ok(output) = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-F", "cn", "-iTCP:80,443", "-sTCP:LISTEN"])
        .output()
    else {
        return Ok(Vec::new());
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let own_active = launchctl_job_loaded(MACOS_ROUTER_LABEL);
    Ok(parse_macos_lsof_conflicts(
        &text,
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
        let exe = std::env::current_exe().map_err(|err| {
            PlatformError::Failed(format!("cannot determine executable path: {err}"))
        })?;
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
    let resolver_path = macos_resolver_path(&target.domain)?;
    let dns_configured = Path::new(&resolver_path).exists();
    let socket_activation_installed =
        Path::new(MACOS_BOOT_PLIST_PATH).exists() && Path::new(MACOS_SOCKET_PLIST_PATH).exists();
    let (socket_activation_active, router_running) = launchctl_job_state(MACOS_ROUTER_LABEL);
    let ca_trusted = Path::new(MACOS_CA_PEM_PATH).exists();

    Ok(PlatformStatus {
        dns_configured,
        socket_activation_installed,
        socket_activation_active,
        ca_trusted,
        router_running,
        detail: vec![
            format!("resolver={dns_configured} ({resolver_path})"),
            format!("router_loaded={socket_activation_active}, running={router_running} ({MACOS_ROUTER_LABEL})"),
        ],
    })
}

pub(super) fn adopt_activated_listeners() -> Result<ActivatedListeners, PlatformError> {
    let https = activate_launchd_tcp_socket("https", 443)?;
    let http = activate_launchd_tcp_socket("http", 80)?;
    let dns = activate_launchd_optional_udp_socket("dns")?;
    Ok(ActivatedListeners { https, http, dns })
}

fn activate_launchd_raw_fd(name: &str) -> Result<OwnedFd, (libc::c_int, PlatformError)> {
    let cname = CString::new(name).map_err(|_| {
        (
            libc::EINVAL,
            PlatformError::Failed("invalid launchd socket name".to_owned()),
        )
    })?;
    let mut fds: *mut libc::c_int = ptr::null_mut();
    let mut cnt: usize = 0;
    // SAFETY: `cname` is NUL-terminated; `fds` and `cnt` are valid out-pointers freed below.
    let rc = unsafe { launch_activate_socket(cname.as_ptr(), &mut fds, &mut cnt) };
    if rc != 0 {
        return Err((
            rc,
            PlatformError::Failed(format!(
                "launch_activate_socket({name}) failed with errno {rc}"
            )),
        ));
    }
    if fds.is_null() || cnt == 0 {
        if !fds.is_null() {
            // SAFETY: allocated by launch_activate_socket.
            unsafe { libc::free(fds.cast()) };
        }
        return Err((
            libc::ENOENT,
            PlatformError::Failed(format!(
                "launch_activate_socket({name}) returned no descriptors"
            )),
        ));
    }
    // SAFETY: `fds` points to `cnt` initialized `c_int` descriptors allocated by launchd.
    let slice = unsafe { std::slice::from_raw_parts(fds, cnt) };
    let adopted = slice[0];
    for &extra in &slice[1..] {
        // SAFETY: closing unexpected duplicate descriptors returned by launchd.
        unsafe { libc::close(extra) };
    }
    // SAFETY: `fds` was allocated by `launch_activate_socket`.
    unsafe { libc::free(fds.cast()) };

    // SAFETY: `adopted` is uniquely owned here; inspecting/setting FD_CLOEXEC prevents leakage.
    let flags = unsafe { libc::fcntl(adopted, libc::F_GETFD) };
    if flags < 0 {
        // SAFETY: closing uniquely owned descriptor on error.
        unsafe { libc::close(adopted) };
        return Err((
            libc::EBADF,
            PlatformError::Failed(format!(
                "failed to read descriptor flags on launchd socket {name}"
            )),
        ));
    }
    // SAFETY: `adopted` is uniquely owned here.
    let set_rc = unsafe { libc::fcntl(adopted, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    if set_rc < 0 {
        // SAFETY: closing uniquely owned descriptor on error.
        unsafe { libc::close(adopted) };
        return Err((
            libc::EBADF,
            PlatformError::Failed(format!("failed to set FD_CLOEXEC on launchd socket {name}")),
        ));
    }
    // SAFETY: `adopted` is a valid, uniquely owned, CLOEXEC descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(adopted as RawFd) })
}

fn activate_launchd_tcp_socket(
    name: &str,
    expected_port: u16,
) -> Result<TcpListener, PlatformError> {
    let owned = activate_launchd_raw_fd(name).map_err(|(_, err)| err)?;
    let listener = rights::tcp_listener(owned).map_err(|err| {
        PlatformError::Failed(format!(
            "launchd socket {name} is not a TCP listener: {err}"
        ))
    })?;
    let addr = listener.local_addr().map_err(|err| {
        PlatformError::Failed(format!("failed to inspect launchd socket {name}: {err}"))
    })?;
    if addr.ip() != IpAddr::V4(MACHINE_LOOPBACK_IP) || addr.port() != expected_port {
        return Err(PlatformError::Failed(format!(
            "launchd socket {name} bound to {addr}, expected {MACHINE_LOOPBACK_IP}:{expected_port}"
        )));
    }
    Ok(listener)
}

fn activate_launchd_optional_udp_socket(name: &str) -> Result<Option<UdpSocket>, PlatformError> {
    let owned = match activate_launchd_raw_fd(name) {
        Ok(fd) => fd,
        Err((libc::ENOENT | libc::ESRCH, _)) => return Ok(None),
        Err((_, err)) => return Err(err),
    };
    let mut sock_type: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `owned` is a valid open descriptor and `sock_type` / `len` are valid out-pointers.
    let rc = unsafe {
        use std::os::fd::AsRawFd;
        libc::getsockopt(
            owned.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut sock_type as *mut libc::c_int).cast(),
            &mut len,
        )
    };
    if rc != 0 || sock_type != libc::SOCK_DGRAM {
        return Err(PlatformError::Failed(format!(
            "launchd socket {name} is not a UDP datagram socket (SO_TYPE={sock_type})"
        )));
    }
    let socket = UdpSocket::from(owned);
    let addr = socket.local_addr().map_err(|err| {
        PlatformError::Failed(format!(
            "failed to inspect launchd UDP socket {name}: {err}"
        ))
    })?;
    if addr.ip() != IpAddr::V4(MACHINE_LOOPBACK_IP) || addr.port() == 0 {
        return Err(PlatformError::Failed(format!(
            "launchd UDP socket {name} bound to {addr}, expected {MACHINE_LOOPBACK_IP}:<port>"
        )));
    }
    Ok(Some(socket))
}

pub(super) fn install_ca_pem_and_trust(
    ca_pem_path: &Path,
    ca_cert_pem: &str,
    trust_fn: impl FnOnce(&Path) -> Result<(), PlatformError>,
) -> Result<(), PlatformError> {
    let previous_ca_pem = read_bounded_optional(ca_pem_path);
    write_root_file(ca_pem_path, ca_cert_pem.as_bytes(), 0o644)?;
    if let Err(err) = trust_fn(ca_pem_path) {
        match previous_ca_pem {
            Some(prev) => {
                let _ = write_root_file(ca_pem_path, prev.as_bytes(), 0o644);
            }
            None => {
                let _ = remove_if_exists(ca_pem_path);
            }
        }
        return Err(err);
    }
    Ok(())
}

fn apply_install_as_root(spec: &InstallSpec) -> Result<(), PlatformError> {
    validate_install_spec(spec)?;
    let target = spec.target();
    let resolver_path = macos_resolver_path(&target.domain)?;

    // Fail closed if another OS account already owns the machine router on 127.0.0.2 (ADR-0047 §2.1).
    if let Some(existing_plist) = read_bounded_optional(Path::new(MACOS_SOCKET_PLIST_PATH)) {
        if let Some(owner) = parse_macos_plist_user(&existing_plist) {
            if owner != spec.target_user {
                return Err(PlatformError::Failed(format!(
                    "machine local-ingress router is already owned by OS user {owner:?}; \
                     refusing overwrite by {:?}",
                    spec.target_user
                )));
            }
        }
    }

    // Trust the Machine Local Root CA in System Keychain FIRST so cancelling prompt #2 leaves
    // zero stray `/etc/resolver` or launchd artifacts behind.
    fs::create_dir_all(MACOS_SUPPORT_DIR)
        .map_err(|err| PlatformError::Failed(format!("create {MACOS_SUPPORT_DIR}: {err}")))?;
    let target_uid = lookup_uid_by_name(&spec.target_user);
    install_ca_pem_and_trust(Path::new(MACOS_CA_PEM_PATH), &spec.ca_cert_pem, |path| {
        run_security_in_user_session(
            target_uid,
            &[
                "add-trusted-cert",
                "-d",
                "-r",
                "trustRoot",
                "-k",
                "/Library/Keychains/System.keychain",
                path.to_str().unwrap_or(MACOS_CA_PEM_PATH),
            ],
        )
    })?;

    fs::create_dir_all("/etc/resolver")
        .map_err(|err| PlatformError::Failed(format!("create /etc/resolver: {err}")))?;
    write_root_file(
        Path::new(&resolver_path),
        render_macos_resolver(&target).as_bytes(),
        0o644,
    )?;
    let _ = Command::new("/usr/bin/dscacheutil")
        .arg("-flushcache")
        .output();
    let _ = Command::new("/usr/bin/killall")
        .args(["-HUP", "mDNSResponder"])
        .output();

    let socket_plist = render_macos_socket_plist(spec)?;
    let boot_plist = render_macos_boot_plist(&target);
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

    let ip_str = target.loopback_ip.to_string();
    run_checked("/sbin/ifconfig", &["lo0", "alias", &ip_str, "up"])?;
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{MACOS_ROUTER_LABEL}")])
        .output();
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{MACOS_BOOT_LABEL}")])
        .output();
    run_checked(
        "/bin/launchctl",
        &["bootstrap", "system", MACOS_BOOT_PLIST_PATH],
    )?;
    for _ in 0..60 {
        if launchctl_job_loaded(MACOS_ROUTER_LABEL) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err(PlatformError::Failed(format!(
        "launchd router job {MACOS_ROUTER_LABEL} did not become loaded within 3s after bootstrapping {MACOS_BOOT_PLIST_PATH}"
    )))
}

fn apply_uninstall_as_root(spec: &UninstallSpec) -> Result<(), PlatformError> {
    validate_uninstall_spec(spec)?;
    let resolver_path = macos_resolver_path(&spec.domain)?;
    let target_uid = verified_state_dir_owner_uid(&spec.state_dir)?;

    // Fail closed if another OS account owns the installed machine router (ADR-0047 §2.1).
    if let (Some(req_uid), Some(existing_plist)) = (
        target_uid,
        read_bounded_optional(Path::new(MACOS_SOCKET_PLIST_PATH)),
    ) {
        if let Some(owner) = parse_macos_plist_user(&existing_plist) {
            if lookup_uid_by_name(&owner) != Some(req_uid) {
                return Err(PlatformError::Failed(format!(
                    "machine local-ingress router is owned by OS user {owner:?}; \
                     refusing uninstall by another account (uid {req_uid})"
                )));
            }
        }
    }

    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{MACOS_ROUTER_LABEL}")])
        .output();
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{MACOS_BOOT_LABEL}")])
        .output();
    remove_if_exists(Path::new(MACOS_BOOT_PLIST_PATH))?;
    remove_if_exists(Path::new(MACOS_SOCKET_PLIST_PATH))?;
    remove_if_exists(Path::new(&resolver_path))?;

    if let Some(ca_pem) = read_bounded_optional(Path::new(MACOS_CA_PEM_PATH)) {
        let _ = run_security_in_user_session(
            target_uid,
            &["remove-trusted-cert", "-d", MACOS_CA_PEM_PATH],
        );
        if let Some(sha1) = pem_cert_sha1_hex(&ca_pem) {
            let _ = Command::new("/usr/bin/security")
                .args([
                    "delete-certificate",
                    "-Z",
                    &sha1,
                    "/Library/Keychains/System.keychain",
                ])
                .output();
        }
        remove_if_exists(Path::new(MACOS_CA_PEM_PATH))?;
    }
    let _ = Command::new("/usr/bin/dscacheutil")
        .arg("-flushcache")
        .output();
    let _ = Command::new("/usr/bin/killall")
        .args(["-HUP", "mDNSResponder"])
        .output();
    let ip_str = spec.loopback_ip.to_string();
    let _ = Command::new("/sbin/ifconfig")
        .args(["lo0", "-alias", &ip_str])
        .output();
    Ok(())
}

pub(super) fn elevation_notice(
    domain: &str,
    enable_cmd: &str,
    disable_cmd: &str,
    timing: ElevationNoticeTiming,
) -> String {
    let lead = match timing {
        ElevationNoticeTiming::BeforeChoice => format!(
            "If you choose https://{domain}, macOS will ask for administrator approval next (Touch ID or password)."
        ),
        ElevationNoticeTiming::DirectEnable => {
            "macOS will ask for administrator approval next (Touch ID or password).".to_owned()
        }
    };
    format!(
        "{lead}\n\
         To make https://{domain} work with trusted HTTPS and no port numbers, Agentic Org adds one small resolver file (/etc/resolver/agentic-org.internal), installs one shared local HTTPS router for this Mac, and trusts a Machine Local Root CA in your System Keychain.\n\
         macOS prompts twice on first setup (once for the local router and DNS, once for Keychain trust) — only once per Mac (additional HQs register with zero prompts). Agentic Org never sees your password: macOS handles it.\n\
         You can change this later with `{enable_cmd}` or `{disable_cmd}` (and in Settings -> Domains)."
    )
}

fn launchctl_job_loaded(label: &str) -> bool {
    launchctl_job_state(label).0
}

fn launchctl_job_state(label: &str) -> (bool, bool) {
    let Ok(output) = Command::new("/bin/launchctl")
        .args(["print", &format!("system/{label}")])
        .output()
    else {
        return (false, false);
    };
    if !output.status.success() {
        return (false, false);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let running = stdout.contains("state = running") || stdout.contains("pid = ");
    (true, running)
}

fn run_security_in_user_session(
    target_uid: Option<u32>,
    args: &[&str],
) -> Result<(), PlatformError> {
    if !has_aqua_session() {
        if let Some(uid) = target_uid {
            let uid_str = uid.to_string();
            let mut full_args = Vec::with_capacity(args.len() + 3);
            full_args.push("asuser");
            full_args.push(uid_str.as_str());
            full_args.push("/usr/bin/security");
            full_args.extend_from_slice(args);
            return run_checked("/bin/launchctl", &full_args);
        }
    }
    run_checked("/usr/bin/security", args)
}

fn lookup_uid_by_name(username: &str) -> Option<u32> {
    let cname = CString::new(username).ok()?;
    account_by_name(&cname)
        .ok()
        .flatten()
        .and_then(|entry| (entry.uid != 0).then_some(entry.uid))
}

fn read_bounded_optional(path: &Path) -> Option<String> {
    let file = open_nofollow_ro(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_READ_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX_READ_BYTES {
        return None;
    }
    String::from_utf8(buf).ok()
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
