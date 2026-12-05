//! Browser-driven provider CLI enrollment: drivers, the single active enrollment, expiry and
//! wipe (`ENROLL-1..7`).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use org_proto::sessions::{EnrollmentSessionView, EnrollmentState};
use zeroize::Zeroizing;

use super::agy_pty::{AgyBinarySource, AgyPtyRunner};
use super::vault::ensure_owner_dirs;
use super::{
    format_rfc3339_ms, is_safe_id, now_ms, random_hex, validate_pasted_code, CredentialVault,
    EnrollmentOutcome, EnrollmentPrompt, EnrollmentVaultError, DEFAULT_ENROLLMENT_TIMEOUT,
};

/// Pluggable backend for CLI sign-in flows (`claude setup-token`, `codex login --device-auth`).
pub trait EnrollmentDriver: Send + Sync {
    fn start(
        &self,
        provider: &str,
        temp_dir: &Path,
    ) -> Result<EnrollmentPrompt, EnrollmentVaultError>;

    fn submit_code(
        &self,
        provider: &str,
        temp_dir: &Path,
        code: &str,
    ) -> Result<EnrollmentOutcome, EnrollmentVaultError>;

    fn poll(
        &self,
        provider: &str,
        temp_dir: &Path,
    ) -> Result<EnrollmentOutcome, EnrollmentVaultError>;

    /// Stops and reaps any active external login process for `temp_dir` (cancellation or expiry).
    fn cancel(&self, _provider: &str, _temp_dir: &Path) {}
}

/// Returns `true` when `provider` selects Google Antigravity (`agy`), which authenticates via
/// interactive PTY `agy acp --login`.
pub(super) fn is_agy_provider(provider: &str) -> bool {
    let trimmed = provider.trim();
    if trimmed.eq_ignore_ascii_case("gemini") || trimmed.eq_ignore_ascii_case("gemini-cli") {
        return false;
    }
    org_office::accounting::canonical_provider_namespace(trimmed) == "google"
}

/// Default CLI enrollment driver (`ADR-0032`): prepares an isolated `0700` temp directory,
/// drives `agy acp --login` behind a PTY for Antigravity, and validates pasted setup tokens /
/// authorization codes for other providers.
#[derive(Debug, Default)]
pub struct CliEnrollmentDriver {
    agy: AgyPtyRunner,
}

impl CliEnrollmentDriver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a driver that resolves runtime executables (such as `agy`) through `runtimes`,
    /// honoring any explicit binary overrides registered there.
    pub fn with_runtimes(runtimes: crate::runtime_registry::RuntimeRegistry) -> Self {
        Self {
            agy: AgyPtyRunner::new(AgyBinarySource::Registry(runtimes)),
        }
    }

    /// Creates a driver pinned to an explicit `agy` executable path.
    pub fn with_agy_binary(agy_binary: PathBuf) -> Self {
        Self {
            agy: AgyPtyRunner::new(AgyBinarySource::Explicit(agy_binary)),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_agy_binary_and_timeouts(
        agy_binary: PathBuf,
        start_timeout: Duration,
        submit_timeout: Duration,
    ) -> Self {
        Self {
            agy: AgyPtyRunner::new(AgyBinarySource::Explicit(agy_binary))
                .with_timeouts(start_timeout, submit_timeout),
        }
    }
}

impl EnrollmentDriver for CliEnrollmentDriver {
    fn start(
        &self,
        provider: &str,
        temp_dir: &Path,
    ) -> Result<EnrollmentPrompt, EnrollmentVaultError> {
        let trimmed = provider.trim();
        let normalized = org_office::accounting::canonical_provider_namespace(trimmed);
        match normalized.as_str() {
            "anthropic" => Ok(EnrollmentPrompt {
                state: EnrollmentState::AwaitingCode,
                auth_url: Some("https://claude.ai/oauth/authorize".to_owned()),
                device_code: None,
                message: Some(
                    "Open the Anthropic authorization URL in your browser and paste the returned setup token or callback code."
                        .to_owned(),
                ),
            }),
            "openai" => Ok(EnrollmentPrompt {
                state: EnrollmentState::PendingBrowser,
                auth_url: Some("https://auth.openai.com/codex/device".to_owned()),
                device_code: Some(format!(
                    "{}-{}",
                    random_hex(2)?.to_ascii_uppercase(),
                    random_hex(2)?.to_ascii_uppercase()
                )),
                message: Some(
                    "Enter the device code at the OpenAI authorization page or paste the issued token."
                        .to_owned(),
                ),
            }),
            "google" | "gemini-cli" => {
                if is_agy_provider(trimmed) {
                    return self.agy.start(temp_dir);
                }
                Ok(EnrollmentPrompt {
                    state: EnrollmentState::AwaitingCode,
                    auth_url: Some("https://aistudio.google.com/app/apikey".to_owned()),
                    device_code: None,
                    message: Some(
                        "Authenticate with Gemini CLI in your browser and paste the returned authorization code or API key."
                            .to_owned(),
                    ),
                })
            }
            "kimi" | "kimi-cli" | "kimi-code" | "moonshot" => Ok(EnrollmentPrompt {
                state: EnrollmentState::AwaitingCode,
                auth_url: Some("https://platform.moonshot.ai/console/api-keys".to_owned()),
                device_code: None,
                message: Some(
                    "Authenticate with Kimi Code CLI and paste the returned OAuth token or API key."
                        .to_owned(),
                ),
            }),
            "pi" | "pi-acp" | "pi-coding-agent" => Ok(EnrollmentPrompt {
                state: EnrollmentState::AwaitingCode,
                auth_url: None,
                device_code: None,
                message: Some(
                    "Paste the API key or OAuth token for your configured Pi ACP provider."
                        .to_owned(),
                ),
            }),
            _ => Err(EnrollmentVaultError::InvalidInput(format!(
                "unsupported enrollment provider `{provider}`"
            ))),
        }
    }

    fn submit_code(
        &self,
        provider: &str,
        temp_dir: &Path,
        code: &str,
    ) -> Result<EnrollmentOutcome, EnrollmentVaultError> {
        let validated = validate_pasted_code(code)?;
        if is_agy_provider(provider) {
            return self.agy.submit_code(temp_dir, validated);
        }
        Ok(EnrollmentOutcome::Completed {
            secret: Zeroizing::new(validated.as_bytes().to_vec()),
            expires_at: None,
            account_hint: Some(format!("{provider}-cli-enrolled")),
        })
    }

    fn poll(
        &self,
        provider: &str,
        temp_dir: &Path,
    ) -> Result<EnrollmentOutcome, EnrollmentVaultError> {
        if is_agy_provider(provider) {
            return self.agy.poll(temp_dir);
        }
        Ok(EnrollmentOutcome::Pending {
            state: EnrollmentState::AwaitingCode,
            message: Some("Waiting for pasted authorization code.".to_owned()),
        })
    }

    fn cancel(&self, provider: &str, temp_dir: &Path) {
        if is_agy_provider(provider) {
            self.agy.cancel(temp_dir);
        }
    }
}

pub(super) struct ActiveEnrollment {
    pub(super) login_id: String,
    pub(super) owner_member_id: String,
    pub(super) connection_id: String,
    pub(super) provider: String,
    pub(super) temp_dir: PathBuf,
    pub(super) state: EnrollmentState,
    pub(super) auth_url: Option<String>,
    pub(super) device_code: Option<String>,
    pub(super) message: Option<String>,
    pub(super) expires_at_ms: u64,
    pub(super) expires_at_rfc3339: String,
    pub(super) submitting: bool,
}

struct SubmittingGuard<'a> {
    sessions: &'a Mutex<HashMap<String, ActiveEnrollment>>,
    login_id: &'a str,
    armed: bool,
}

impl Drop for SubmittingGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = sessions.get_mut(self.login_id) {
            entry.submitting = false;
        }
    }
}

impl ActiveEnrollment {
    fn view(&self) -> EnrollmentSessionView {
        EnrollmentSessionView {
            login_id: self.login_id.clone(),
            connection_id: self.connection_id.clone(),
            provider: self.provider.clone(),
            state: self.state,
            auth_url: self.auth_url.clone(),
            device_code: self.device_code.clone(),
            expires_at: self.expires_at_rfc3339.clone(),
            message: self.message.clone(),
        }
    }

    fn is_terminal(&self) -> bool {
        matches!(
            self.state,
            EnrollmentState::Completed
                | EnrollmentState::Cancelled
                | EnrollmentState::Expired
                | EnrollmentState::Failed
        )
    }
}

/// Manages browser-driven CLI enrollments for one office:
/// - Caller-bound `login_id` (only the owner who started it may poll/submit/cancel)
/// - At most 1 active enrollment per `(office, connection)` (`ENROLL-4`)
/// - 15-minute expiry (`ENROLL-4`)
/// - Fresh `0700` temp directory wiped on terminal transitions (`ENROLL-1`, `ENROLL-4`)
/// - Releases session lock around driver I/O
pub struct EnrollmentManager {
    pub(super) vault: CredentialVault,
    pub(super) temp_root: PathBuf,
    pub(super) driver: Arc<dyn EnrollmentDriver>,
    pub(super) timeout: Duration,
    pub(super) sessions: Mutex<HashMap<String, ActiveEnrollment>>,
}

impl EnrollmentManager {
    pub fn new(
        vault: CredentialVault,
        temp_root: PathBuf,
        driver: Arc<dyn EnrollmentDriver>,
    ) -> Self {
        Self::with_timeout(vault, temp_root, driver, DEFAULT_ENROLLMENT_TIMEOUT)
    }

    pub fn with_timeout(
        vault: CredentialVault,
        temp_root: PathBuf,
        driver: Arc<dyn EnrollmentDriver>,
        timeout: Duration,
    ) -> Self {
        Self {
            vault,
            temp_root,
            driver,
            timeout,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub fn vault(&self) -> &CredentialVault {
        &self.vault
    }

    /// Starts a new enrollment for `connection_id`, bound to `owner_member_id`.
    pub fn start(
        &self,
        owner_member_id: &str,
        connection_id: &str,
        provider: &str,
    ) -> Result<EnrollmentSessionView, EnrollmentVaultError> {
        if !is_safe_id(connection_id) {
            return Err(EnrollmentVaultError::InvalidInput(
                "invalid connection_id".to_owned(),
            ));
        }
        let login_id = format!("enroll-{}", random_hex(12)?);
        let temp_dir = self.temp_root.join(&login_id);
        let now = now_ms();
        let expires_at_ms = now.saturating_add(self.timeout.as_millis() as u64);
        let expired_before = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let expired = Self::expire_stale_locked(&mut sessions, now);
            if sessions
                .values()
                .any(|s| s.connection_id == connection_id && !s.is_terminal())
            {
                drop(sessions);
                self.cleanup_cancelled(expired);
                return Err(EnrollmentVaultError::Conflict(
                    "an enrollment session is already active for this provider connection"
                        .to_owned(),
                ));
            }
            if let Err(err) = ensure_owner_dirs(&temp_dir) {
                drop(sessions);
                self.cleanup_cancelled(expired);
                return Err(err);
            }
            sessions.insert(
                login_id.clone(),
                ActiveEnrollment {
                    login_id: login_id.clone(),
                    owner_member_id: owner_member_id.to_owned(),
                    connection_id: connection_id.to_owned(),
                    provider: provider.to_owned(),
                    temp_dir: temp_dir.clone(),
                    state: EnrollmentState::PendingBrowser,
                    auth_url: None,
                    device_code: None,
                    message: None,
                    expires_at_ms,
                    expires_at_rfc3339: format_rfc3339_ms(expires_at_ms),
                    submitting: false,
                },
            );
            expired
        };
        self.cleanup_cancelled(expired_before);

        // Run driver outside the mutex.
        let started = self.driver.start(provider, &temp_dir);
        let (result, to_cleanup) = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let mut cleanup = Self::expire_stale_locked(&mut sessions, now_ms());
            let Some(entry) = sessions.get_mut(&login_id) else {
                cleanup.push((provider.to_owned(), temp_dir.clone()));
                drop(sessions);
                self.cleanup_cancelled(cleanup);
                return Err(EnrollmentVaultError::NotFound(
                    "enrollment session not found".into(),
                ));
            };
            if entry.is_terminal() {
                cleanup.push((entry.provider.clone(), entry.temp_dir.clone()));
                (Ok(entry.view()), cleanup)
            } else {
                match started {
                    Ok(prompt) => {
                        entry.state = prompt.state;
                        entry.auth_url = prompt.auth_url;
                        entry.device_code = prompt.device_code;
                        entry.message = prompt.message;
                        (Ok(entry.view()), cleanup)
                    }
                    Err(err) => {
                        cleanup.push((entry.provider.clone(), entry.temp_dir.clone()));
                        sessions.remove(&login_id);
                        (Err(err), cleanup)
                    }
                }
            }
        };
        self.cleanup_cancelled(to_cleanup);
        result
    }

    /// Polls enrollment status for `(owner_member_id, connection_id, login_id)`.
    pub fn status(
        &self,
        owner_member_id: &str,
        connection_id: &str,
        login_id: &str,
    ) -> Result<EnrollmentSessionView, EnrollmentVaultError> {
        let (target, expired) = {
            let now = now_ms();
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let expired = Self::expire_stale_locked(&mut sessions, now);
            let target =
                match find_owned_mut(&mut sessions, owner_member_id, connection_id, login_id) {
                    Ok(entry) if entry.is_terminal() || entry.submitting => Ok(Ok(entry.view())),
                    Ok(entry) => Ok(Err((entry.provider.clone(), entry.temp_dir.clone()))),
                    Err(err) => Err(err),
                };
            (target, expired)
        };
        self.cleanup_cancelled(expired);
        let (provider, temp_dir) = match target? {
            Ok(view) => return Ok(view),
            Err(pair) => pair,
        };
        let polled = self.driver.poll(&provider, &temp_dir);
        self.apply_outcome(owner_member_id, connection_id, login_id, polled, false)
    }

    /// Submits a pasted callback/auth code for `(owner_member_id, connection_id, login_id)` (`ENROLL-2`).
    pub fn submit_code(
        &self,
        owner_member_id: &str,
        connection_id: &str,
        login_id: &str,
        code: &str,
    ) -> Result<EnrollmentSessionView, EnrollmentVaultError> {
        let validated = validate_pasted_code(code)?;
        let (target, expired) = {
            let now = now_ms();
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let expired = Self::expire_stale_locked(&mut sessions, now);
            let target = find_owned_mut(&mut sessions, owner_member_id, connection_id, login_id)
                .and_then(|entry| {
                    if entry.state == EnrollmentState::Expired {
                        return Err(EnrollmentVaultError::Expired(
                            "enrollment session has expired".to_owned(),
                        ));
                    }
                    if entry.is_terminal() {
                        return Err(EnrollmentVaultError::Conflict(
                            "enrollment session is already finished".to_owned(),
                        ));
                    }
                    if entry.submitting {
                        return Err(EnrollmentVaultError::Conflict(
                            "enrollment code submission is already in progress".to_owned(),
                        ));
                    }
                    entry.submitting = true;
                    Ok((entry.provider.clone(), entry.temp_dir.clone()))
                });
            (target, expired)
        };
        self.cleanup_cancelled(expired);
        let (provider, temp_dir) = target?;
        let mut guard = SubmittingGuard {
            sessions: &self.sessions,
            login_id,
            armed: true,
        };
        let outcome = self.driver.submit_code(&provider, &temp_dir, validated);
        let res = self.apply_outcome(owner_member_id, connection_id, login_id, outcome, true);
        guard.armed = false;
        res
    }

    /// Cancels an enrollment, terminates any active login subprocess, and immediately wipes its
    /// `0700` temp dir (`ENROLL-4`).
    pub fn cancel(
        &self,
        owner_member_id: &str,
        connection_id: &str,
        login_id: &str,
    ) -> Result<EnrollmentSessionView, EnrollmentVaultError> {
        let (result, to_cleanup) = {
            let now = now_ms();
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let mut cleanup = Self::expire_stale_locked(&mut sessions, now);
            let res = find_owned_mut(&mut sessions, owner_member_id, connection_id, login_id).map(
                |entry| {
                    cleanup.push((entry.provider.clone(), entry.temp_dir.clone()));
                    if !entry.is_terminal() {
                        entry.state = EnrollmentState::Cancelled;
                        entry.message = Some("Enrollment cancelled.".to_owned());
                    }
                    entry.view()
                },
            );
            (res, cleanup)
        };
        self.cleanup_cancelled(to_cleanup);
        result
    }

    /// Returns the temp directory path for a login_id (for testing cleanup verification).
    pub fn temp_dir_for(&self, login_id: &str) -> PathBuf {
        self.temp_root.join(login_id)
    }

    fn cleanup_cancelled(&self, entries: Vec<(String, PathBuf)>) {
        for (provider, temp_dir) in entries {
            self.driver.cancel(&provider, &temp_dir);
            let _ = fs::remove_dir_all(&temp_dir);
        }
    }

    fn apply_outcome(
        &self,
        owner_member_id: &str,
        connection_id: &str,
        login_id: &str,
        outcome: Result<EnrollmentOutcome, EnrollmentVaultError>,
        reject_if_terminal: bool,
    ) -> Result<EnrollmentSessionView, EnrollmentVaultError> {
        let (result, to_cleanup) = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let mut cleanup = Self::expire_stale_locked(&mut sessions, now_ms());
            let entry =
                match find_owned_mut(&mut sessions, owner_member_id, connection_id, login_id) {
                    Ok(e) => e,
                    Err(err) => {
                        drop(sessions);
                        self.cleanup_cancelled(cleanup);
                        return Err(err);
                    }
                };
            if reject_if_terminal {
                entry.submitting = false;
            }
            if entry.is_terminal() {
                cleanup.push((entry.provider.clone(), entry.temp_dir.clone()));
                let res = if reject_if_terminal {
                    if entry.state == EnrollmentState::Expired {
                        Err(EnrollmentVaultError::Expired(
                            "enrollment session has expired".to_owned(),
                        ))
                    } else {
                        Err(EnrollmentVaultError::Conflict(
                            "enrollment session is already finished".to_owned(),
                        ))
                    }
                } else {
                    Ok(entry.view())
                };
                (res, cleanup)
            } else {
                let res = match outcome {
                    Ok(EnrollmentOutcome::Completed {
                        secret,
                        expires_at,
                        account_hint,
                    }) => {
                        let stored = self.vault.store_wrapped(
                            &entry.connection_id,
                            &entry.provider,
                            &secret,
                            expires_at,
                            account_hint,
                        );
                        cleanup.push((entry.provider.clone(), entry.temp_dir.clone()));
                        match stored {
                            Ok(_) => {
                                entry.state = EnrollmentState::Completed;
                                entry.message = Some("Credential enrolled and wrapped.".to_owned());
                                Ok(entry.view())
                            }
                            Err(err) => {
                                entry.state = EnrollmentState::Failed;
                                entry.message =
                                    Some("Failed to store wrapped credential.".to_owned());
                                Err(err)
                            }
                        }
                    }
                    Ok(EnrollmentOutcome::Pending { state, message }) => {
                        entry.state = state;
                        if message.is_some() {
                            entry.message = message;
                        }
                        Ok(entry.view())
                    }
                    Ok(EnrollmentOutcome::Failed(msg)) => {
                        cleanup.push((entry.provider.clone(), entry.temp_dir.clone()));
                        entry.state = EnrollmentState::Failed;
                        entry.message = Some(msg);
                        Ok(entry.view())
                    }
                    Err(err) => {
                        cleanup.push((entry.provider.clone(), entry.temp_dir.clone()));
                        entry.state = EnrollmentState::Failed;
                        entry.message = Some(err.to_string());
                        Err(err)
                    }
                };
                (res, cleanup)
            }
        };
        self.cleanup_cancelled(to_cleanup);
        result
    }

    fn expire_stale_locked(
        sessions: &mut HashMap<String, ActiveEnrollment>,
        now: u64,
    ) -> Vec<(String, PathBuf)> {
        let mut expired = Vec::new();
        for entry in sessions.values_mut() {
            if !entry.is_terminal() && now >= entry.expires_at_ms {
                expired.push((entry.provider.clone(), entry.temp_dir.clone()));
                entry.state = EnrollmentState::Expired;
                entry.message = Some("Enrollment session expired.".to_owned());
            }
        }
        expired
    }
}

pub(super) fn find_owned_mut<'a>(
    sessions: &'a mut HashMap<String, ActiveEnrollment>,
    owner_member_id: &str,
    connection_id: &str,
    login_id: &str,
) -> Result<&'a mut ActiveEnrollment, EnrollmentVaultError> {
    let entry = sessions
        .get_mut(login_id)
        .filter(|e| e.connection_id == connection_id)
        .ok_or_else(|| EnrollmentVaultError::NotFound("enrollment session not found".into()))?;
    if entry.owner_member_id != owner_member_id {
        return Err(EnrollmentVaultError::NotAuthorized(
            "enrollment session belongs to another caller".into(),
        ));
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_enrollment_driver_matches_gemini_aliases_untrimmed_inputs_and_all_acp_vendors() {
        let dir = tempfile::tempdir().unwrap();
        let fake_agy = dir.path().join("fake-agy");
        std::fs::write(
            &fake_agy,
            "#!/bin/sh\necho 'Open this link:'\necho '  https://accounts.google.com/o/oauth2/auth?client_id=test&state=xyz'\necho 'Then paste:'\nread -r code\nmkdir -p \"$5/antigravity-cli\"\nprintf '%s' '{\"access_token\":\"ya29.fake\"}' > \"$5/antigravity-cli/antigravity-oauth-token\"\n",
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&fake_agy, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let driver = CliEnrollmentDriver::with_agy_binary(fake_agy);
        let tmp = dir.path().join("enroll-test");
        std::fs::create_dir_all(&tmp).unwrap();

        for gemini in ["gemini", "gemini-cli", " gemini ", " GEMINI-CLI "] {
            let prompt = driver
                .start(gemini, &tmp)
                .unwrap_or_else(|e| panic!("provider `{gemini}` failed: {e}"));
            assert_eq!(prompt.state, EnrollmentState::AwaitingCode);
            assert_eq!(
                prompt.auth_url.as_deref(),
                Some("https://aistudio.google.com/app/apikey"),
                "provider `{gemini}` must route to Gemini CLI auth URL"
            );
        }

        for agy in ["agy", " agy ", "google", "antigravity"] {
            let agy_tmp = dir.path().join(format!("enroll-{}", agy.trim()));
            std::fs::create_dir_all(&agy_tmp).unwrap();
            let prompt = driver.start(agy, &agy_tmp).unwrap();
            assert_eq!(prompt.state, EnrollmentState::AwaitingCode);
            assert_eq!(
                prompt.auth_url.as_deref(),
                Some("https://accounts.google.com/o/oauth2/auth?client_id=test&state=xyz"),
                "provider `{agy}` must route to live PTY Google OAuth URL (never 404 antigravity.google/auth)"
            );
            driver.cancel(agy, &agy_tmp);
        }

        for kimi in ["kimi", " kimi ", "kimi-cli", "kimi-code", "moonshot"] {
            let prompt = driver.start(kimi, &tmp).unwrap();
            assert_eq!(prompt.state, EnrollmentState::AwaitingCode);
            assert_eq!(
                prompt.auth_url.as_deref(),
                Some("https://platform.moonshot.ai/console/api-keys"),
                "provider `{kimi}` must route to Moonshot/Kimi auth URL"
            );
        }

        for pi in ["pi", " pi ", "pi-acp", "pi-coding-agent"] {
            let prompt = driver.start(pi, &tmp).unwrap();
            assert_eq!(prompt.state, EnrollmentState::AwaitingCode);
            assert!(prompt.auth_url.is_none());
            assert!(prompt.message.as_deref().unwrap_or("").contains("Pi ACP"));
        }

        assert!(matches!(
            driver.start("unknown-provider", &tmp),
            Err(EnrollmentVaultError::InvalidInput(_))
        ));
    }
}
