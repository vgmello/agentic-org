//! macOS local-ingress OS adapter (ADR-0046 / TASK-381).
//!
//! - Split-DNS via `/etc/resolver/<domain>` (`nameserver 127.0.0.<slot>`, `port <15350+slot>`).
//! - Serialized boot LaunchDaemon adds `lo0 alias 127.0.0.<slot> up` BEFORE bootstrapping the
//!   per-instance socket-activated plist stored outside `/Library/LaunchDaemons`.
//! - Adopts launchd sockets `"https"` (`:443`) and `"http"` (`:80`) via `launch_activate_socket`.
//! - System Keychain CA trust via `/usr/bin/security add-trusted-cert -d -r trustRoot`.
//! - Elevation via static `/usr/bin/osascript` passing `[bin, spec_path]` through `on run argv`
//!   (ZERO untrusted string interpolation into AppleScript) or `HeadlessFallbackRequired`.

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::CString;
use std::fs::{self, Permissions};
use std::io::IsTerminal;
use std::net::{IpAddr, TcpListener};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use org_platform::fs::{
    find_safe_setuid_root_executable_in_dirs, resolve_safe_executable_file, write_owner_only_file,
};
use org_platform::posix::{account_by_name, effective_uid};
use org_platform::socket::rights;

use super::render::{
    format_headless_fallback_command, macos_labels_and_paths, parse_macos_lsof_conflicts,
    parse_macos_resolver_ip_port, pem_cert_sha1_hex, render_macos_boot_plist,
    render_macos_resolver, render_macos_socket_plist, validate_install_spec, validate_target,
    validate_uninstall_spec, MACOS_SUPPORT_DIR,
};
use super::spec_file::{safe_remove_bridge_socket, verified_bridge_owner_uid, TempSpecFile};
use super::types::{
    ActivatedListeners, ElevationNoticeTiming, InstallSpec, LocalIngressTarget, PlatformError,
    PlatformStatus, PortConflict, PreflightReport, RootApplySpec, UninstallSpec,
};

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

pub(super) fn installed_ca_cert_pem(target: &LocalIngressTarget) -> Option<String> {
    use std::io::Read;
    let (_, _, _, _, ca_pem_path, _) = macos_labels_and_paths(target);
    let file = org_platform::fs::open_nofollow_ro(Path::new(&ca_pem_path)).ok()?;
    let mut buf = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut buf).ok()?;
    if buf.len() > 64 * 1024 {
        return None;
    }
    let text = String::from_utf8(buf).ok()?;
    text.contains("BEGIN CERTIFICATE").then_some(text)
}

pub(super) fn installed_loopback_ip_and_port(
    domain: &str,
    instance_name: Option<&str>,
) -> Option<(std::net::Ipv4Addr, Option<u16>)> {
    use std::io::Read;
    super::validate::validate_local_domain(domain).ok()?;
    if let Some(slug) = instance_name.filter(|n| *n != "default") {
        if !super::validate::is_valid_instance_slug(slug) {
            return None;
        }
    }
    let resolver_path = format!("/etc/resolver/{domain}");
    let file = org_platform::fs::open_nofollow_ro(Path::new(&resolver_path)).ok()?;
    let mut buf = Vec::new();
    file.take(4096).read_to_end(&mut buf).ok()?;
    let contents = String::from_utf8(buf).ok()?;
    parse_macos_resolver_ip_port(&contents)
}

pub(super) fn check_port_conflicts(
    target: &LocalIngressTarget,
) -> Result<Vec<PortConflict>, PlatformError> {
    validate_target(target)?;
    let (_, sock_label, _, _, _, _) = macos_labels_and_paths(target);
    // Use lsof field output (`-F cn`) so process names with spaces parse unambiguously.
    let Ok(output) = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-F", "cn", "-iTCP:80,443", "-sTCP:LISTEN"])
        .output()
    else {
        return Ok(Vec::new());
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let own_active = launchctl_job_loaded(&sock_label);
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
    let (_, sock_label, boot_plist, sock_plist, ca_pem_path, resolver_path) =
        macos_labels_and_paths(target);
    let dns_configured = Path::new(&resolver_path).exists();
    let socket_activation_installed =
        Path::new(&boot_plist).exists() && Path::new(&sock_plist).exists();
    let socket_activation_active = launchctl_job_loaded(&sock_label);
    let ca_trusted = Path::new(&ca_pem_path).exists();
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
            format!("resolver={dns_configured} ({resolver_path})"),
            format!("socket_job_loaded={socket_activation_active} ({sock_label})"),
        ],
    })
}

pub(super) fn adopt_activated_listeners() -> Result<ActivatedListeners, PlatformError> {
    let https = activate_launchd_socket("https", 443)?;
    let http = activate_launchd_socket("http", 80)?;
    let https_ip = https.local_addr().map(|a| a.ip()).ok();
    let http_ip = http.local_addr().map(|a| a.ip()).ok();
    if https_ip != http_ip {
        return Err(PlatformError::Failed(format!(
            "launchd https ({https_ip:?}) and http ({http_ip:?}) listeners must share one loopback IP"
        )));
    }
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

    // SAFETY: `adopted` is uniquely owned here; reading its descriptor flags is safe.
    let flags = unsafe { libc::fcntl(adopted, libc::F_GETFD) };
    if flags < 0 {
        // SAFETY: `adopted` is an open descriptor exclusively owned by this function.
        unsafe { libc::close(adopted) };
        return Err(PlatformError::Failed(format!(
            "failed to read descriptor flags on launchd socket {name}"
        )));
    }
    // SAFETY: `adopted` is uniquely owned here; setting FD_CLOEXEC prevents descriptor leakage.
    let set_rc = unsafe { libc::fcntl(adopted, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    if set_rc < 0 {
        // SAFETY: `adopted` is an open descriptor exclusively owned by this function.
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
    let valid_ip = matches!(addr.ip(), IpAddr::V4(ip) if {
        let o = ip.octets();
        o[0] == 127 && o[1] == 0 && o[2] == 0 && (2..=254).contains(&o[3])
    });
    if !valid_ip || addr.port() != expected_port {
        return Err(PlatformError::Failed(format!(
            "launchd socket {name} bound to {addr}, expected 127.0.0.<n>:{expected_port}"
        )));
    }
    Ok(listener)
}

pub(super) fn install_ca_pem_and_trust(
    ca_pem_path: &Path,
    ca_cert_pem: &str,
    trust_fn: impl FnOnce(&Path) -> Result<(), PlatformError>,
) -> Result<(), PlatformError> {
    let previous_ca_pem = fs::read(ca_pem_path).ok();
    write_root_file(ca_pem_path, ca_cert_pem.as_bytes(), 0o644)?;
    if let Err(err) = trust_fn(ca_pem_path) {
        match previous_ca_pem {
            Some(prev) => {
                let _ = write_root_file(ca_pem_path, &prev, 0o644);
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
    let (boot_label, sock_label, boot_plist_path, sock_plist_path, ca_pem_path, resolver_path) =
        macos_labels_and_paths(&target);

    // Trust the Local Root CA in System Keychain FIRST so cancelling the second macOS
    // authorization prompt leaves zero stray `/etc/resolver` or launchd artifacts behind (and
    // restores any previously trusted CA PEM on re-enable cancel).
    fs::create_dir_all(MACOS_SUPPORT_DIR)
        .map_err(|err| PlatformError::Failed(format!("create {MACOS_SUPPORT_DIR}: {err}")))?;
    let target_uid = lookup_uid_by_name(&spec.target_user);
    install_ca_pem_and_trust(Path::new(&ca_pem_path), &spec.ca_cert_pem, |path| {
        run_security_in_user_session(
            target_uid,
            &[
                "add-trusted-cert",
                "-d",
                "-r",
                "trustRoot",
                "-k",
                "/Library/Keychains/System.keychain",
                path.to_str().unwrap_or(&ca_pem_path),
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
    write_root_file(Path::new(&sock_plist_path), socket_plist.as_bytes(), 0o644)?;
    write_root_file(Path::new(&boot_plist_path), boot_plist.as_bytes(), 0o644)?;

    let ip_str = target.loopback_ip.to_string();
    run_checked("/sbin/ifconfig", &["lo0", "alias", &ip_str, "up"])?;
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{sock_label}")])
        .output();
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{boot_label}")])
        .output();
    run_checked("/bin/launchctl", &["bootstrap", "system", &boot_plist_path])?;
    for _ in 0..60 {
        if launchctl_job_loaded(&sock_label) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err(PlatformError::Failed(format!(
        "launchd socket job {sock_label} did not become loaded within 3s after bootstrapping {boot_plist_path}"
    )))
}

fn apply_uninstall_as_root(spec: &UninstallSpec) -> Result<(), PlatformError> {
    validate_uninstall_spec(spec)?;
    let target = spec.target_for_artifacts();
    let target_uid = verified_bridge_owner_uid(&spec.bridge_socket_path)?;
    let (boot_label, sock_label, boot_plist_path, sock_plist_path, ca_pem_path, resolver_path) =
        macos_labels_and_paths(&target);

    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{sock_label}")])
        .output();
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("system/{boot_label}")])
        .output();
    remove_if_exists(Path::new(&boot_plist_path))?;
    remove_if_exists(Path::new(&sock_plist_path))?;
    remove_if_exists(Path::new(&resolver_path))?;

    if let Some(ca_pem) = installed_ca_cert_pem(&target) {
        let _ =
            run_security_in_user_session(target_uid, &["remove-trusted-cert", "-d", &ca_pem_path]);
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
        remove_if_exists(Path::new(&ca_pem_path))?;
    } else if Path::new(&ca_pem_path).exists() {
        let _ =
            run_security_in_user_session(target_uid, &["remove-trusted-cert", "-d", &ca_pem_path]);
        remove_if_exists(Path::new(&ca_pem_path))?;
    }
    let _ = Command::new("/usr/bin/dscacheutil")
        .arg("-flushcache")
        .output();
    let _ = Command::new("/usr/bin/killall")
        .args(["-HUP", "mDNSResponder"])
        .output();
    if let Some(ip) = spec.loopback_ip {
        let ip_str = ip.to_string();
        let _ = Command::new("/sbin/ifconfig")
            .args(["lo0", "-alias", &ip_str])
            .output();
    }
    safe_remove_bridge_socket(&spec.bridge_socket_path)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ElevationPlan {
    /// Interactive macOS desktop without terminal sudo: Apple native GUI sheet (Touch ID / password).
    AquaOnly,
    /// Interactive macOS desktop in a TTY: native Apple GUI sheet first (Touch ID / Apple Watch
    /// works out of the box without editing `/etc/pam.d/sudo_local`), falling back to terminal
    /// `sudo` only if `osascript` itself cannot elevate (never on user cancel or post-elevation
    /// apply failure).
    AquaThenSudo,
    /// Interactive non-Aqua session (e.g. SSH with a TTY): terminal `sudo`.
    SudoOnly,
    /// Neither Aqua nor TTY sudo: caller must print the copyable `sudo` command.
    Headless,
}

pub(super) fn plan_elevation(aqua: bool, has_tty_sudo: bool) -> ElevationPlan {
    match (aqua, has_tty_sudo) {
        (true, false) => ElevationPlan::AquaOnly,
        (true, true) => ElevationPlan::AquaThenSudo,
        (false, true) => ElevationPlan::SudoOnly,
        (false, false) => ElevationPlan::Headless,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum OsascriptOutcome {
    Success,
    Cancelled,
    /// `osascript` itself could not spawn or obtain authorization (e.g. spawn error or negative
    /// AppleEvent/SecurityAgent error code): safe to fall back to TTY `sudo` under `AquaThenSudo`.
    Unavailable(String),
    /// Elevation succeeded and `_apply-root` returned an error: surface directly without re-prompting.
    Failed(String),
}

pub(super) fn classify_osascript_stderr(stderr: &str) -> OsascriptOutcome {
    let lower = stderr.to_ascii_lowercase();
    if stderr.contains("(-128)")
        || stderr.contains("(-60006)")
        || lower.contains("user canceled")
        || lower.contains("authorization was canceled")
    {
        return OsascriptOutcome::Cancelled;
    }
    if has_trailing_negative_applescript_error_code(stderr) {
        return OsascriptOutcome::Unavailable(stderr.to_owned());
    }
    OsascriptOutcome::Failed(stderr.to_owned())
}

/// Returns `true` only when `stderr` ends with an AppleScript/SecurityAgent negative error code
/// token `(-<digits>)` (preceded by whitespace or start of string). Post-elevation shell failures
/// end with a positive exit code like `(1)` even if inner macOS tools logged negative `OSStatus`
/// codes earlier in the message (e.g. `(-25294) (1)`), so those stay `OsascriptOutcome::Failed`.
fn has_trailing_negative_applescript_error_code(stderr: &str) -> bool {
    let trimmed = stderr.trim_end();
    let Some(without_close) = trimmed.strip_suffix(')') else {
        return false;
    };
    let Some((prefix, digits)) = without_close.rsplit_once("(-") else {
        return false;
    };
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (prefix.is_empty() || prefix.ends_with(char::is_whitespace))
}

fn run_osascript_elevate(canonical_bin: &Path, spec_path: &Path) -> OsascriptOutcome {
    let output = match Command::new("/usr/bin/osascript")
        .args(["-e", OSASCRIPT_ELEVATE_SCRIPT, "--"])
        .arg(canonical_bin)
        .arg(spec_path)
        .output()
    {
        Ok(output) => output,
        Err(err) => {
            return OsascriptOutcome::Unavailable(format!("failed to invoke osascript: {err}"));
        }
    };
    if output.status.success() {
        return OsascriptOutcome::Success;
    }
    classify_osascript_stderr(&String::from_utf8_lossy(&output.stderr))
}

fn map_sudo_outcome(outcome: SudoOutcome) -> Result<(), PlatformError> {
    match outcome {
        SudoOutcome::Success => Ok(()),
        SudoOutcome::Cancelled => Err(PlatformError::ElevationCancelled),
        SudoOutcome::Failed(code) => Err(PlatformError::Failed(format!(
            "sudo privilege elevation failed (exit code {code})"
        ))),
    }
}

pub(super) fn execute_elevation_plan(
    plan: ElevationPlan,
    fallback_cmd: String,
    run_osascript: impl FnOnce() -> OsascriptOutcome,
    run_sudo: impl FnOnce() -> Result<SudoOutcome, PlatformError>,
) -> Result<(), PlatformError> {
    match plan {
        ElevationPlan::Headless => Err(PlatformError::HeadlessFallbackRequired {
            command: fallback_cmd,
            reason: "no interactive macOS Aqua GUI session available".to_owned(),
        }),
        ElevationPlan::AquaOnly => match run_osascript() {
            OsascriptOutcome::Success => Ok(()),
            OsascriptOutcome::Cancelled => Err(PlatformError::ElevationCancelled),
            OsascriptOutcome::Unavailable(stderr) | OsascriptOutcome::Failed(stderr) => {
                Err(PlatformError::Failed(format!(
                    "macOS privilege elevation failed: {}",
                    stderr.trim()
                )))
            }
        },
        ElevationPlan::AquaThenSudo => match run_osascript() {
            OsascriptOutcome::Success => Ok(()),
            OsascriptOutcome::Cancelled => Err(PlatformError::ElevationCancelled),
            OsascriptOutcome::Failed(stderr) => Err(PlatformError::Failed(format!(
                "macOS privilege elevation failed: {}",
                stderr.trim()
            ))),
            OsascriptOutcome::Unavailable(_) => map_sudo_outcome(run_sudo()?),
        },
        ElevationPlan::SudoOnly => map_sudo_outcome(run_sudo()?),
    }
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

    let tty_sudo = (std::io::stdin().is_terminal() && std::io::stderr().is_terminal())
        .then(|| find_safe_setuid_root_executable_in_dirs(&["/usr/bin"], "sudo"))
        .flatten();
    let plan = plan_elevation(has_aqua_session(), tty_sudo.is_some());
    if plan == ElevationPlan::Headless {
        return Err(PlatformError::HeadlessFallbackRequired {
            command: fallback_cmd,
            reason: "no interactive macOS Aqua GUI session available".to_owned(),
        });
    }

    let spec_file = TempSpecFile::write(spec)?;
    execute_elevation_plan(
        plan,
        fallback_cmd,
        || run_osascript_elevate(&canonical_bin, spec_file.path()),
        || {
            let sudo_bin = tty_sudo
                .as_ref()
                .ok_or_else(|| PlatformError::Failed("sudo binary unavailable".to_owned()))?;
            run_sudo_shielding_sigint(sudo_bin, &canonical_bin, spec_file.path())
        },
    )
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
         To make https://{domain} work with trusted HTTPS and no port numbers, Agentic Org adds one small resolver file (/etc/resolver/{domain}), registers its local HTTPS loopback service, and trusts a per-instance Local Root CA in your System Keychain.\n\
         macOS prompts twice on first setup (once for the local service and DNS, once for Keychain trust) — only once per instance. Agentic Org never sees your password: macOS handles it.\n\
         You can change this later with `{enable_cmd}` or `{disable_cmd}` (and in Settings -> Domains)."
    )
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
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Runs `/usr/bin/security <args>` inside the target user's interactive Aqua session when elevated
/// from `osascript` (whose detached root session has no GUI access, causing modern macOS
/// `SecTrustSettingsSetTrustSettings` to deny trust-store updates with "no user interaction was
/// possible"). When already in Aqua (e.g. `sudo` in Terminal), runs `/usr/bin/security` directly.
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

static SUDO_GOT_SIGINT: AtomicBool = AtomicBool::new(false);

extern "C" fn record_sudo_sigint(_sig: libc::c_int) {
    SUDO_GOT_SIGINT.store(true, Ordering::Relaxed);
}

struct SigintShield {
    previous: libc::sigaction,
}

impl SigintShield {
    fn install() -> Option<Self> {
        SUDO_GOT_SIGINT.store(false, Ordering::SeqCst);
        // SAFETY: `libc::sigaction` is a plain C struct where zero-initialization is valid before
        // populating `sa_sigaction`, `sa_mask`, and `sa_flags`.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = record_sudo_sigint as *const () as usize;
        action.sa_flags = 0;
        // SAFETY: `action.sa_mask` is valid writable storage for `sigemptyset`.
        unsafe { libc::sigemptyset(&mut action.sa_mask) };
        // SAFETY: `previous` is an output buffer populated by `libc::sigaction`.
        let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
        // SAFETY: Installs a signal-safe `AtomicBool::store` handler for `SIGINT` while waiting
        // on `sudo` so `execve` resets `SIGINT` to `SIG_DFL` in `sudo` (allowing `sudo` to restore
        // TTY echo cleanly on Ctrl+C) while keeping the parent alive to drop `TempSpecFile` and
        // return `PlatformError::ElevationCancelled`. Restored unconditionally in `Drop`.
        if unsafe { libc::sigaction(libc::SIGINT, &action, &mut previous) } == 0 {
            Some(Self { previous })
        } else {
            None
        }
    }
}

impl Drop for SigintShield {
    fn drop(&mut self) {
        // SAFETY: Restores the exact `sigaction` saved by `SigintShield::install`.
        unsafe {
            libc::sigaction(libc::SIGINT, &self.previous, ptr::null_mut());
        }
    }
}

pub(super) enum SudoOutcome {
    Success,
    Cancelled,
    Failed(i32),
}

fn run_sudo_shielding_sigint(
    sudo_bin: &Path,
    canonical_bin: &Path,
    spec_path: &Path,
) -> Result<SudoOutcome, PlatformError> {
    let _shield = SigintShield::install();
    let mut child = Command::new(sudo_bin)
        .arg("--")
        .arg(canonical_bin)
        .args(["domain", "_apply-root", "--spec"])
        .arg(spec_path)
        .spawn()
        .map_err(|err| PlatformError::Failed(format!("failed to invoke sudo: {err}")))?;
    let status = loop {
        match child.wait() {
            Ok(status) => break status,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(PlatformError::Failed(format!(
                    "failed waiting for sudo: {err}"
                )))
            }
        }
    };
    if status.success() {
        return Ok(SudoOutcome::Success);
    }
    if SUDO_GOT_SIGINT.load(Ordering::SeqCst) || status.code().is_none() {
        return Ok(SudoOutcome::Cancelled);
    }
    Ok(SudoOutcome::Failed(status.code().unwrap_or(1)))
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
