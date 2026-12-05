//! Interactive PTY enrollment runner for Google Antigravity (`agy acp --login`).
//!
//! Spawns `agy acp --login --disable-telemetry --gemini-dir <temp_dir> --app-data-dir antigravity-cli`
//! inside a controlling pseudo-terminal with `AGY_CLI_DISABLE_AUTO_UPDATE=1`, captures the live
//! Google OAuth authorization URL emitted by `agy`, feeds the operator's pasted authorization code
//! or callback URL back to the same live PTY session so PKCE `code_verifier`/`state` stay intact,
//! and reads the resulting `antigravity-cli/antigravity-oauth-token` file safely (`O_NOFOLLOW`,
//! `O_NONBLOCK`, `S_ISREG`, bounded size) into a zeroizing buffer for vault wrapping.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_proto::sessions::EnrollmentState;
use zeroize::Zeroizing;

use super::{EnrollmentOutcome, EnrollmentPrompt, EnrollmentVaultError};

/// Relative path under `--gemini-dir` where `agy acp --login` writes its OAuth token file.
pub const AGY_OAUTH_TOKEN_REL: &str = "antigravity-cli/antigravity-oauth-token";
/// Upper bound on an `agy` OAuth token file read from the temporary enrollment directory.
pub(crate) const MAX_AGY_TOKEN_FILE_BYTES: u64 = 64 * 1024;
/// Upper bound on captured PTY diagnostic output per enrollment attempt.
const MAX_PTY_OUTPUT_BYTES: usize = 64 * 1024;
/// Upper bound on an extracted OAuth authorization URL.
const MAX_AUTH_URL_BYTES: usize = 4096;
/// Upper bound on redacted failure messages surfaced to callers.
const MAX_ERROR_DETAIL_BYTES: usize = 240;

const DEFAULT_START_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_SUBMIT_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_SLICE: Duration = Duration::from_millis(25);
const TERM_GRACE: Duration = Duration::from_millis(250);

const INHERITED_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "USER",
    "LOGNAME",
];

/// Binary source used by [`AgyPtyRunner`] to locate the `agy` executable.
#[derive(Clone, Default)]
pub(crate) enum AgyBinarySource {
    #[default]
    Auto,
    Explicit(PathBuf),
    Registry(crate::runtime_registry::RuntimeRegistry),
}

impl std::fmt::Debug for AgyBinarySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auto => f.write_str("Auto"),
            Self::Explicit(p) => f.debug_tuple("Explicit").field(p).finish(),
            Self::Registry(_) => f.write_str("Registry(..)"),
        }
    }
}

impl AgyBinarySource {
    pub(crate) fn resolve(&self) -> Result<PathBuf, EnrollmentVaultError> {
        match self {
            Self::Explicit(path) => {
                if !path.is_absolute() {
                    return Err(EnrollmentVaultError::Io(
                        "agy executable path must be absolute".to_owned(),
                    ));
                }
                org_platform::fs::resolve_safe_executable_file(path).ok_or_else(|| {
                    EnrollmentVaultError::Io("agy executable is not available".to_owned())
                })
            }
            Self::Registry(reg) => {
                let adapter = reg.resolve("agy").map_err(|_| {
                    EnrollmentVaultError::Io("agy runtime adapter is not registered".to_owned())
                })?;
                reg.resolve_binary(adapter.as_ref(), None).map_err(|_| {
                    EnrollmentVaultError::Io("agy executable not found on this host".to_owned())
                })
            }
            Self::Auto => {
                let env_path = std::env::var_os("PATH");
                let home = std::env::var_os("HOME").map(PathBuf::from);
                crate::runtime_registry::resolve_binary_in_dirs(
                    "agy",
                    None,
                    env_path.as_deref(),
                    home.as_deref(),
                )
                .map_err(|_| {
                    EnrollmentVaultError::Io("agy executable not found on this host".to_owned())
                })
            }
        }
    }
}

struct LivePtyChild {
    child: Child,
    controller: File,
    output: Zeroizing<Vec<u8>>,
    /// Serializes reaping (`try_wait` / `wait`) against external process-group signals so
    /// `ActiveHandle::cancel` can never signal `pid` after the child has been reaped.
    reaped: Arc<Mutex<bool>>,
}

impl LivePtyChild {
    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn drain_nonblocking(&mut self) {
        let mut chunk = [0u8; 4096];
        loop {
            match self.controller.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => append_bounded(&mut self.output, &chunk[..n], MAX_PTY_OUTPUT_BYTES),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                // On Linux, reading a PTY master after the slave closes yields EIO.
                Err(_) => break,
            }
        }
    }

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut reaped = self.reaped.lock().unwrap_or_else(|p| p.into_inner());
        if *reaped {
            return Ok(None);
        }
        match self.child.try_wait()? {
            Some(status) => {
                *reaped = true;
                Ok(Some(status))
            }
            None => Ok(None),
        }
    }

    /// Single teardown choke-point: terminates the child process group (`SIGTERM`, short grace,
    /// then `SIGKILL`) and reaps the child so no `agy acp --login` process is ever orphaned.
    fn terminate_and_reap(&mut self) {
        let pid = self.child.id();
        {
            let mut reaped = self.reaped.lock().unwrap_or_else(|p| p.into_inner());
            if *reaped {
                return;
            }
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                *reaped = true;
                return;
            }
            let _ = org_platform::posix::terminate_group(pid);
        }
        let grace_deadline = Instant::now() + TERM_GRACE;
        while Instant::now() < grace_deadline {
            if matches!(self.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut reaped = self.reaped.lock().unwrap_or_else(|p| p.into_inner());
        if *reaped {
            return;
        }
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            *reaped = true;
            return;
        }
        let _ = org_platform::posix::force_kill_group(pid);
        let _ = self.child.kill();
        let _ = self.child.wait();
        *reaped = true;
    }
}

impl Drop for LivePtyChild {
    fn drop(&mut self) {
        self.terminate_and_reap();
    }
}

struct ActiveHandle {
    pid: u32,
    cancelled: AtomicBool,
    reaped: Arc<Mutex<bool>>,
    inner: Mutex<Option<LivePtyChild>>,
}

impl ActiveHandle {
    fn new(child: LivePtyChild) -> Self {
        Self {
            pid: child.pid(),
            cancelled: AtomicBool::new(false),
            reaped: Arc::clone(&child.reaped),
            inner: Mutex::new(Some(child)),
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        // Signal the process group only while the child is still unreaped; holding `reaped`
        // across `terminate_group` prevents signaling a recycled PID after a concurrent reap.
        {
            let reaped = self.reaped.lock().unwrap_or_else(|p| p.into_inner());
            if !*reaped {
                let _ = org_platform::posix::terminate_group(self.pid);
            }
        }
        if let Ok(mut guard) = self.inner.try_lock() {
            if let Some(mut live) = guard.take() {
                live.terminate_and_reap();
            }
        }
    }
}

/// Manages active PTY `agy acp --login` processes keyed by each enrollment's `0700` temp dir.
pub(crate) struct AgyPtyRunner {
    binary: AgyBinarySource,
    start_timeout: Duration,
    submit_timeout: Duration,
    active: Mutex<HashMap<PathBuf, Arc<ActiveHandle>>>,
}

impl std::fmt::Debug for AgyPtyRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgyPtyRunner")
            .field("binary", &self.binary)
            .field("start_timeout", &self.start_timeout)
            .field("submit_timeout", &self.submit_timeout)
            .finish()
    }
}

impl Default for AgyPtyRunner {
    fn default() -> Self {
        Self::new(AgyBinarySource::Auto)
    }
}

impl AgyPtyRunner {
    pub(crate) fn new(binary: AgyBinarySource) -> Self {
        Self {
            binary,
            start_timeout: DEFAULT_START_TIMEOUT,
            submit_timeout: DEFAULT_SUBMIT_TIMEOUT,
            active: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_timeouts(
        mut self,
        start_timeout: Duration,
        submit_timeout: Duration,
    ) -> Self {
        self.start_timeout = start_timeout;
        self.submit_timeout = submit_timeout;
        self
    }

    pub(crate) fn start(&self, temp_dir: &Path) -> Result<EnrollmentPrompt, EnrollmentVaultError> {
        let binary = self.binary.resolve()?;
        let canon_temp = temp_dir.canonicalize().map_err(|_| {
            EnrollmentVaultError::Io("could not resolve enrollment temp directory".to_owned())
        })?;
        let mut live = spawn_agy_login(&binary, &canon_temp)?;

        let deadline = Instant::now() + self.start_timeout;
        let auth_url = loop {
            live.drain_nonblocking();
            if let Some(url) = extract_complete_https_url(&live.output) {
                // Drain any prompt lines that are already ready in the PTY buffer.
                std::thread::sleep(Duration::from_millis(15));
                live.drain_nonblocking();
                break url;
            }
            if let Some(status) = live.try_wait().map_err(|_| {
                EnrollmentVaultError::Io("could not poll agy login process".to_owned())
            })? {
                live.drain_nonblocking();
                let detail = format_redacted_pty_error(
                    &live.output,
                    &[],
                    &format!("agy login exited early ({})", describe_exit(status)),
                );
                return Err(EnrollmentVaultError::Io(detail));
            }
            let now = Instant::now();
            if now >= deadline {
                live.terminate_and_reap();
                return Err(EnrollmentVaultError::Io(
                    "timed out waiting for agy login authorization URL".to_owned(),
                ));
            }
            let wait = (deadline - now).min(POLL_SLICE);
            let _ = org_platform::posix::poll_readable(live.controller.as_raw_fd(), wait);
        };

        let handle = Arc::new(ActiveHandle::new(live));
        let prev = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(temp_dir.to_path_buf(), handle);
        if let Some(old) = prev {
            old.cancel();
        }

        Ok(EnrollmentPrompt {
            state: EnrollmentState::AwaitingCode,
            auth_url: Some(auth_url),
            device_code: None,
            message: Some(
                "Open the authorization URL in your browser to sign in with Google, then paste the authorization code or full callback URL."
                    .to_owned(),
            ),
        })
    }

    pub(crate) fn submit_code(
        &self,
        temp_dir: &Path,
        code: &str,
    ) -> Result<EnrollmentOutcome, EnrollmentVaultError> {
        let Some(handle) = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(temp_dir)
            .cloned()
        else {
            return Err(EnrollmentVaultError::Conflict(
                "no active agy login process for this enrollment session; start enrollment again"
                    .to_owned(),
            ));
        };

        let live = {
            let mut guard = handle.inner.lock().unwrap_or_else(|p| p.into_inner());
            let Some(live) = guard.take() else {
                return Err(EnrollmentVaultError::Conflict(
                    "agy login submission is already in progress".to_owned(),
                ));
            };
            live
        };

        let result = self.drive_submit(&handle, live, temp_dir, code);
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if active
            .get(temp_dir)
            .is_some_and(|h| Arc::ptr_eq(h, &handle))
        {
            active.remove(temp_dir);
        }
        result
    }

    fn drive_submit(
        &self,
        handle: &ActiveHandle,
        mut live: LivePtyChild,
        temp_dir: &Path,
        code: &str,
    ) -> Result<EnrollmentOutcome, EnrollmentVaultError> {
        if handle.cancelled.load(Ordering::SeqCst) {
            live.terminate_and_reap();
            return Err(EnrollmentVaultError::Conflict(
                "enrollment session was cancelled".to_owned(),
            ));
        }

        live.output.clear();
        let mut payload = Zeroizing::new(Vec::with_capacity(code.len() + 1));
        payload.extend_from_slice(code.as_bytes());
        payload.push(b'\n');
        let write_res =
            write_all_nonblocking(&mut live.controller, &payload, Duration::from_secs(5));
        drop(payload);
        if write_res.is_err() {
            live.drain_nonblocking();
            live.terminate_and_reap();
            let detail = format_redacted_pty_error(
                &live.output,
                &[code],
                "failed to send authorization code to agy login process",
            );
            return Ok(EnrollmentOutcome::Failed(detail));
        }

        let deadline = Instant::now() + self.submit_timeout;
        let status = loop {
            live.drain_nonblocking();
            if handle.cancelled.load(Ordering::SeqCst) {
                live.terminate_and_reap();
                return Err(EnrollmentVaultError::Conflict(
                    "enrollment session was cancelled".to_owned(),
                ));
            }
            if let Some(status) = live.try_wait().map_err(|_| {
                live.terminate_and_reap();
                EnrollmentVaultError::Io("could not wait for agy login process".to_owned())
            })? {
                live.drain_nonblocking();
                break status;
            }
            let now = Instant::now();
            if now >= deadline {
                live.terminate_and_reap();
                return Ok(EnrollmentOutcome::Failed(
                    "agy login timed out waiting for OAuth token exchange".to_owned(),
                ));
            }
            let wait = (deadline - now).min(POLL_SLICE);
            let _ = org_platform::posix::poll_readable(live.controller.as_raw_fd(), wait);
        };

        if !status.success() {
            let detail = format_redacted_pty_error(
                &live.output,
                &[code],
                &format!("agy login failed ({})", describe_exit(status)),
            );
            return Ok(EnrollmentOutcome::Failed(detail));
        }

        let token_bytes = read_agy_token_file(temp_dir)?;
        Ok(EnrollmentOutcome::Completed {
            secret: token_bytes,
            expires_at: None,
            account_hint: Some("agy-cli-enrolled".to_owned()),
        })
    }

    pub(crate) fn poll(&self, temp_dir: &Path) -> Result<EnrollmentOutcome, EnrollmentVaultError> {
        let Some(handle) = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(temp_dir)
            .cloned()
        else {
            return Ok(EnrollmentOutcome::Pending {
                state: EnrollmentState::AwaitingCode,
                message: None,
            });
        };

        let mut guard = handle.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(live) = guard.as_mut() else {
            return Ok(EnrollmentOutcome::Pending {
                state: EnrollmentState::AwaitingCode,
                message: None,
            });
        };
        live.drain_nonblocking();
        if let Some(status) = live
            .try_wait()
            .map_err(|_| EnrollmentVaultError::Io("could not poll agy login process".to_owned()))?
        {
            live.drain_nonblocking();
            let output = Zeroizing::new(std::mem::take(&mut *live.output));
            *guard = None;
            drop(guard);
            let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
            if active
                .get(temp_dir)
                .is_some_and(|h| Arc::ptr_eq(h, &handle))
            {
                active.remove(temp_dir);
            }
            drop(active);
            if status.success() {
                if let Ok(token_bytes) = read_agy_token_file(temp_dir) {
                    return Ok(EnrollmentOutcome::Completed {
                        secret: token_bytes,
                        expires_at: None,
                        account_hint: Some("agy-cli-enrolled".to_owned()),
                    });
                }
            }
            let detail = format_redacted_pty_error(
                &output,
                &[],
                &format!(
                    "agy login exited before completion ({})",
                    describe_exit(status)
                ),
            );
            return Ok(EnrollmentOutcome::Failed(detail));
        }
        Ok(EnrollmentOutcome::Pending {
            state: EnrollmentState::AwaitingCode,
            message: None,
        })
    }

    pub(crate) fn cancel(&self, temp_dir: &Path) {
        let handle = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(temp_dir);
        if let Some(handle) = handle {
            handle.cancel();
        }
    }
}

impl Drop for AgyPtyRunner {
    fn drop(&mut self) {
        let handles: Vec<Arc<ActiveHandle>> = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain()
            .map(|(_, h)| h)
            .collect();
        for handle in handles {
            handle.cancel();
        }
    }
}

fn spawn_agy_login(binary: &Path, canon_temp: &Path) -> Result<LivePtyChild, EnrollmentVaultError> {
    let (controller_fd, terminal_fd) =
        org_platform::posix::open_pseudo_terminal().map_err(|_| {
            EnrollmentVaultError::Io("could not allocate pseudo-terminal for agy login".to_owned())
        })?;
    // Disable PTY echo so pasted authorization codes / callback URLs are never reflected back.
    org_platform::posix::disable_terminal_echo(&terminal_fd)
        .map_err(|_| EnrollmentVaultError::Io("could not disable PTY terminal echo".to_owned()))?;
    org_platform::posix::set_nonblocking(&controller_fd, true).map_err(|_| {
        EnrollmentVaultError::Io("could not configure non-blocking PTY controller".to_owned())
    })?;

    let stdin_fd = terminal_fd.try_clone().map_err(|_| {
        EnrollmentVaultError::Io("could not duplicate PTY terminal descriptor".to_owned())
    })?;
    let stdout_fd = terminal_fd.try_clone().map_err(|_| {
        EnrollmentVaultError::Io("could not duplicate PTY terminal descriptor".to_owned())
    })?;
    let stderr_fd = terminal_fd;

    let mut cmd = Command::new(binary);
    cmd.args(["acp", "--login", "--disable-telemetry", "--gemini-dir"])
        .arg(canon_temp)
        .args(["--app-data-dir", "antigravity-cli"])
        .current_dir(canon_temp)
        .env_clear();

    for &key in INHERITED_ENV_ALLOWLIST {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("HOME", canon_temp)
        .env("TMPDIR", canon_temp)
        .env("AGY_CONFIG_DIR", canon_temp)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("BROWSER", "true")
        .stdin(Stdio::from(stdin_fd))
        .stdout(Stdio::from(stdout_fd))
        .stderr(Stdio::from(stderr_fd));

    org_platform::posix::with_controlling_terminal(&mut cmd);

    let child = cmd
        .spawn()
        .map_err(|_| EnrollmentVaultError::Io("failed to start agy login process".to_owned()))?;
    Ok(LivePtyChild {
        child,
        controller: File::from(controller_fd),
        output: Zeroizing::new(Vec::new()),
        reaped: Arc::new(Mutex::new(false)),
    })
}

/// Safely reads `<temp_dir>/antigravity-cli/antigravity-oauth-token` without following any
/// intermediate or leaf symlink, rejecting FIFOs/devices, empty files, and oversized files.
pub(crate) fn read_agy_token_file(
    temp_dir: &Path,
) -> Result<Zeroizing<Vec<u8>>, EnrollmentVaultError> {
    let canon_temp = temp_dir.canonicalize().map_err(|_| {
        EnrollmentVaultError::Io("enrollment temp directory unavailable".to_owned())
    })?;
    let file = org_platform::fs::open_regular_beneath(&canon_temp, Path::new(AGY_OAUTH_TOKEN_REL))
        .map_err(|_| {
            EnrollmentVaultError::Io(
                "agy login did not produce a valid OAuth token file".to_owned(),
            )
        })?;
    let mut buf = Zeroizing::new(Vec::new());
    file.take(MAX_AGY_TOKEN_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| EnrollmentVaultError::Io("could not read agy OAuth token file".to_owned()))?;
    if buf.is_empty() {
        return Err(EnrollmentVaultError::Io(
            "agy login produced an empty OAuth token file".to_owned(),
        ));
    }
    if buf.len() as u64 > MAX_AGY_TOKEN_FILE_BYTES {
        return Err(EnrollmentVaultError::Io(
            "agy OAuth token file exceeds maximum allowed size".to_owned(),
        ));
    }
    Ok(buf)
}

fn write_all_nonblocking(file: &mut File, data: &[u8], timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let mut written = 0;
    while written < data.len() {
        match file.write(&data[written..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "PTY controller closed",
                ));
            }
            Ok(n) => written += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "PTY write timed out",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn append_bounded(buf: &mut Vec<u8>, chunk: &[u8], limit: usize) {
    let remaining = limit.saturating_sub(buf.len());
    if remaining == 0 {
        return;
    }
    buf.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
}

fn describe_exit(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit code {code}"),
        None => "terminated by signal".to_owned(),
    }
}

/// Strips ANSI CSI/OSC escape sequences and returns the first complete `https://` URL that is
/// followed by whitespace (ensuring a partial chunk is never returned truncated).
pub(crate) fn extract_complete_https_url(raw: &[u8]) -> Option<String> {
    let text = strip_ansi(&String::from_utf8_lossy(raw));
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find("https://") {
        let start = search_from + rel;
        let rest = &text[start..];
        let end_rel = rest.find(|c: char| c.is_ascii_whitespace())?;
        let candidate = rest[..end_rel].trim_end_matches(['.', ',', ')', ']']);
        if candidate.len() > "https://".len()
            && candidate.len() <= MAX_AUTH_URL_BYTES
            && candidate.bytes().all(|b| b.is_ascii_graphic())
        {
            return Some(candidate.to_owned());
        }
        search_from = start + end_rel;
    }
    None
}

fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                i += 2;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b']' {
                i += 2;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            i += 1;
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn format_redacted_pty_error(raw_output: &[u8], active_secrets: &[&str], fallback: &str) -> String {
    let stripped = strip_ansi(&String::from_utf8_lossy(raw_output));
    let scrubbed = org_redact::redact_text(&stripped, active_secrets);
    let last_line = scrubbed
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty());
    let Some(detail) = last_line else {
        return fallback.to_owned();
    };
    let combined = format!("{fallback}: {detail}");
    if combined.len() <= MAX_ERROR_DETAIL_BYTES {
        return combined;
    }
    let suffix = "…";
    let budget = MAX_ERROR_DETAIL_BYTES.saturating_sub(suffix.len());
    let cut = combined.floor_char_boundary(budget.min(combined.len()));
    format!("{}{suffix}", &combined[..cut])
}

#[cfg(test)]
#[path = "agy_pty_tests.rs"]
mod tests;
