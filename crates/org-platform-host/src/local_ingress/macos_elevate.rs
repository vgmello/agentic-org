//! macOS privilege elevation (`osascript` Touch ID first on Aqua desktop, TTY `sudo` fallback,
//! and headless command reporting) extracted from `macos.rs` for modularity (`ADR-0047`).

#![deny(unsafe_op_in_unsafe_fn)]

use std::io::IsTerminal;
use std::path::Path;
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use org_platform::fs::{find_safe_setuid_root_executable_in_dirs, resolve_safe_executable_file};

use super::render::format_headless_fallback_command;
use super::spec_file::TempSpecFile;
use super::types::{PlatformError, RootApplySpec};

const OSASCRIPT_ELEVATE_SCRIPT: &str = r#"on run argv
set binPath to item 1 of argv
set specPath to item 2 of argv
do shell script (quoted form of binPath) & " domain _apply-root --spec " & (quoted form of specPath) with administrator privileges
end run"#;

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
    /// `osascript` itself could not spawn or obtain authorization (spawn error or trailing negative
    /// AppleEvent/SecurityAgent error code): safe to fall back to TTY `sudo` under `AquaThenSudo`.
    Unavailable(String),
    /// Elevation succeeded and `_apply-root` returned an error: surface directly without re-prompting.
    Failed(String),
}

pub(super) enum SudoOutcome {
    Success,
    Cancelled,
    Failed(i32),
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

pub(super) fn elevate_and_apply(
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

pub(super) fn has_aqua_session() -> bool {
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        return false;
    }
    Command::new("/bin/launchctl")
        .arg("managername")
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "Aqua")
        .unwrap_or(false)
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
        // SAFETY: `libc::sigaction` is a plain C struct where zero-initialization is valid.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = record_sudo_sigint as *const () as usize;
        action.sa_flags = 0;
        // SAFETY: `action.sa_mask` is valid writable storage for `sigemptyset`.
        unsafe { libc::sigemptyset(&mut action.sa_mask) };
        // SAFETY: `previous` is an output buffer populated by `libc::sigaction`.
        let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
        // SAFETY: Installs a signal-safe `AtomicBool::store` handler for `SIGINT` while waiting
        // on `sudo`; restored unconditionally in `Drop`.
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
