//! GitHub OAuth Device Flow state machine and authenticated `/user` lookup (`ADR-0051`).
//!
//! All device-flow endpoints are fixed inside `org-github` (`https://github.com/login/device/code`
//! and `https://github.com/login/oauth/access_token`, no `Authorization` header, JSON bodies,
//! `Accept: application/json`). Errors never echo response bodies. Any `refresh_token` returned
//! by GitHub is zeroized and dropped immediately (refresh is out of scope for S1).

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::config::validate_html_url;
use crate::error::GitHubError;
use crate::http::{
    validate_bearer_token, GitHubHttpClient, GitHubHttpRequest, HttpMethod, LoginEndpoint,
    DEFAULT_HTTP_TIMEOUT,
};

/// Public OAuth client ID of the Agentic Org GitHub App (`agentic-org-hq`; not a secret).
pub const PUBLIC_APP_CLIENT_ID: &str = "Iv23lieC6VivWf7jTaKV";

/// RFC 8628 device code grant type required by GitHub's `/login/oauth/access_token`.
pub const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// Maximum accepted response body size for device-flow and `/user` JSON payloads (64 KiB).
pub const MAX_DEVICE_RESPONSE_BYTES: usize = 64 * 1024;

/// Minimum RFC 8628 device-flow polling interval in seconds.
pub const MIN_POLL_INTERVAL_SECS: u64 = 5;

/// Maximum accepted device-flow polling interval in seconds.
pub const MAX_POLL_INTERVAL_SECS: u64 = 600;

const MAX_EXPIRES_IN_SECS: u64 = 86_400;

/// Verified device-code initiation returned by `POST https://github.com/login/device/code`.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceCodeStart {
    pub device_code: Zeroizing<String>,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

impl fmt::Debug for DeviceCodeStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceCodeStart")
            .field("device_code", &"<redacted>")
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish()
    }
}

/// Terminal non-user failure of a device-flow poll. Never stores raw response bodies or token text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceFlowFailure {
    DeviceFlowDisabled,
    IncorrectClientCredentials,
    IncorrectDeviceCode,
    UnsupportedGrantType,
    HttpStatus(u16),
    MalformedResponse,
    OversizedResponse,
    OtherError,
}

/// Outcome of one `POST https://github.com/login/oauth/access_token` poll.
#[derive(Clone, PartialEq, Eq)]
pub enum DevicePollOutcome {
    AuthorizationPending,
    SlowDown { next_interval_secs: u64 },
    Token(Zeroizing<String>),
    ExpiredToken,
    AccessDenied,
    Failed(DeviceFlowFailure),
}

impl fmt::Debug for DevicePollOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthorizationPending => f.write_str("AuthorizationPending"),
            Self::SlowDown { next_interval_secs } => f
                .debug_struct("SlowDown")
                .field("next_interval_secs", next_interval_secs)
                .finish(),
            Self::Token(_) => f.write_str("Token(<redacted>)"),
            Self::ExpiredToken => f.write_str("ExpiredToken"),
            Self::AccessDenied => f.write_str("AccessDenied"),
            Self::Failed(reason) => f.debug_tuple("Failed").field(reason).finish(),
        }
    }
}

/// Authenticated GitHub user identity from `GET https://api.github.com/user`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubUser {
    pub login: String,
    pub id: u64,
}

#[derive(Serialize)]
struct DeviceCodeRequest<'a> {
    client_id: &'a str,
}

#[derive(Serialize)]
struct AccessTokenRequest<'a> {
    client_id: &'a str,
    device_code: &'a str,
    grant_type: &'a str,
}

#[derive(Deserialize)]
struct RawDeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    #[serde(default)]
    interval: Option<u64>,
}

impl Drop for RawDeviceCodeResponse {
    fn drop(&mut self) {
        self.device_code.zeroize();
    }
}

#[derive(Deserialize)]
struct RawAccessTokenResponse {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    interval: Option<u64>,
}

impl Drop for RawAccessTokenResponse {
    fn drop(&mut self) {
        if let Some(tok) = &mut self.access_token {
            tok.zeroize();
        }
        if let Some(rt) = &mut self.refresh_token {
            rt.zeroize();
        }
    }
}

#[derive(Deserialize)]
struct RawGitHubUser {
    login: String,
    id: u64,
}

/// Initiates a GitHub OAuth device flow against `POST https://github.com/login/device/code`.
pub fn start_device_flow(
    client: &dyn GitHubHttpClient,
    client_id: &str,
) -> Result<DeviceCodeStart, GitHubError> {
    validate_client_id(client_id)?;
    let body = Zeroizing::new(
        serde_json::to_string(&DeviceCodeRequest { client_id }).map_err(|_| {
            GitHubError::InvalidConfig("failed to encode device code request".into())
        })?,
    );
    let req = GitHubHttpRequest::login(LoginEndpoint::DeviceCode, body, DEFAULT_HTTP_TIMEOUT)?;
    let resp = client.send(&req)?;
    if resp.body.len() > MAX_DEVICE_RESPONSE_BYTES {
        return Err(GitHubError::Transport(
            "GitHub device code response exceeded size limit".into(),
        ));
    }
    if resp.status != 200 {
        return Err(GitHubError::Transport(format!(
            "GitHub device code start returned HTTP {}",
            resp.status
        )));
    }
    let mut raw: RawDeviceCodeResponse = serde_json::from_slice(&resp.body).map_err(|_| {
        GitHubError::Transport("GitHub device code response could not be parsed".into())
    })?;
    let device_code = Zeroizing::new(std::mem::take(&mut raw.device_code));
    if device_code.is_empty()
        || device_code.len() > 512
        || device_code.chars().any(char::is_control)
    {
        return Err(GitHubError::Transport(
            "GitHub device code response contained an invalid device_code".into(),
        ));
    }
    if raw.user_code.is_empty()
        || raw.user_code.len() > 64
        || raw.user_code.chars().any(char::is_control)
    {
        return Err(GitHubError::Transport(
            "GitHub device code response contained an invalid user_code".into(),
        ));
    }
    let verification_uri = validate_verification_uri(&raw.verification_uri)?;
    if raw.expires_in == 0 || raw.expires_in > MAX_EXPIRES_IN_SECS {
        return Err(GitHubError::Transport(
            "GitHub device code response contained an out-of-range expires_in".into(),
        ));
    }
    let interval = raw
        .interval
        .unwrap_or(MIN_POLL_INTERVAL_SECS)
        .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
    Ok(DeviceCodeStart {
        device_code,
        user_code: raw.user_code.clone(),
        verification_uri,
        expires_in: raw.expires_in,
        interval,
    })
}

/// Performs one device-flow token poll against `POST https://github.com/login/oauth/access_token`.
///
/// Any `refresh_token` present in the response is zeroized and dropped immediately.
pub fn poll_device_token(
    client: &dyn GitHubHttpClient,
    client_id: &str,
    device_code: &str,
    current_interval_secs: u64,
) -> Result<DevicePollOutcome, GitHubError> {
    validate_client_id(client_id)?;
    if device_code.is_empty()
        || device_code.len() > 512
        || device_code.chars().any(char::is_control)
    {
        return Err(GitHubError::InvalidConfig(
            "device code is empty or contains disallowed characters".into(),
        ));
    }
    let body = Zeroizing::new(
        serde_json::to_string(&AccessTokenRequest {
            client_id,
            device_code,
            grant_type: DEVICE_GRANT_TYPE,
        })
        .map_err(|_| GitHubError::InvalidConfig("failed to encode access token request".into()))?,
    );
    let req = GitHubHttpRequest::login(LoginEndpoint::AccessToken, body, DEFAULT_HTTP_TIMEOUT)?;
    let resp = client.send(&req)?;
    if resp.body.len() > MAX_DEVICE_RESPONSE_BYTES {
        return Ok(DevicePollOutcome::Failed(
            DeviceFlowFailure::OversizedResponse,
        ));
    }
    if resp.status != 200 {
        return Ok(DevicePollOutcome::Failed(DeviceFlowFailure::HttpStatus(
            resp.status,
        )));
    }
    let Ok(mut raw) = serde_json::from_slice::<RawAccessTokenResponse>(&resp.body) else {
        return Ok(DevicePollOutcome::Failed(
            DeviceFlowFailure::MalformedResponse,
        ));
    };
    if let Some(err) = raw.error.as_deref() {
        let outcome = match err {
            "authorization_pending" => DevicePollOutcome::AuthorizationPending,
            "slow_down" => {
                let min_next = current_interval_secs.saturating_add(5);
                let next = raw
                    .interval
                    .unwrap_or(min_next)
                    .max(min_next)
                    .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
                DevicePollOutcome::SlowDown {
                    next_interval_secs: next,
                }
            }
            "expired_token" => DevicePollOutcome::ExpiredToken,
            "access_denied" => DevicePollOutcome::AccessDenied,
            "device_flow_disabled" => {
                DevicePollOutcome::Failed(DeviceFlowFailure::DeviceFlowDisabled)
            }
            "incorrect_client_credentials" => {
                DevicePollOutcome::Failed(DeviceFlowFailure::IncorrectClientCredentials)
            }
            "incorrect_device_code" => {
                DevicePollOutcome::Failed(DeviceFlowFailure::IncorrectDeviceCode)
            }
            "unsupported_grant_type" => {
                DevicePollOutcome::Failed(DeviceFlowFailure::UnsupportedGrantType)
            }
            _ => DevicePollOutcome::Failed(DeviceFlowFailure::OtherError),
        };
        return Ok(outcome);
    }
    let Some(token) = raw.access_token.take() else {
        return Ok(DevicePollOutcome::Failed(
            DeviceFlowFailure::MalformedResponse,
        ));
    };
    let token = Zeroizing::new(token);
    if validate_bearer_token(token.as_str()).is_err() {
        return Ok(DevicePollOutcome::Failed(
            DeviceFlowFailure::MalformedResponse,
        ));
    }
    // `raw` drops here, zeroizing any `refresh_token`.
    Ok(DevicePollOutcome::Token(token))
}

/// Resolves the GitHub login and numeric user ID via `GET https://api.github.com/user`.
pub fn fetch_authenticated_user(
    client: &dyn GitHubHttpClient,
    access_token: &str,
) -> Result<GitHubUser, GitHubError> {
    let req = GitHubHttpRequest::api(
        HttpMethod::Get,
        "/user",
        Zeroizing::new(access_token.to_owned()),
        None,
        DEFAULT_HTTP_TIMEOUT,
    )?;
    let resp = client.send(&req)?;
    if resp.body.len() > MAX_DEVICE_RESPONSE_BYTES {
        return Err(GitHubError::Transport(
            "GitHub user response exceeded size limit".into(),
        ));
    }
    if resp.status != 200 {
        return Err(GitHubError::Transport(format!(
            "GitHub user lookup returned HTTP {}",
            resp.status
        )));
    }
    let raw: RawGitHubUser = serde_json::from_slice(&resp.body)
        .map_err(|_| GitHubError::Transport("GitHub user response could not be parsed".into()))?;
    validate_github_login(&raw.login)?;
    if raw.id == 0 {
        return Err(GitHubError::Transport(
            "GitHub user response contained an invalid user id".into(),
        ));
    }
    Ok(GitHubUser {
        login: raw.login,
        id: raw.id,
    })
}

fn validate_client_id(client_id: &str) -> Result<(), GitHubError> {
    if client_id.is_empty()
        || client_id.len() > 128
        || !client_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(GitHubError::InvalidConfig(
            "GitHub App client_id is empty or contains disallowed characters".into(),
        ));
    }
    Ok(())
}

fn validate_verification_uri(raw: &str) -> Result<String, GitHubError> {
    let validated = validate_html_url(raw).ok_or_else(|| {
        GitHubError::Transport("GitHub device verification_uri is invalid".into())
    })?;
    let rest = validated.strip_prefix("https://").unwrap_or("");
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if !host.eq_ignore_ascii_case("github.com") {
        return Err(GitHubError::Transport(
            "GitHub device verification_uri must target https://github.com".into(),
        ));
    }
    Ok(validated)
}

fn validate_github_login(login: &str) -> Result<(), GitHubError> {
    let valid = !login.is_empty()
        && login.len() <= 64
        && !login.starts_with('-')
        && !login.ends_with('-')
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    if !valid {
        return Err(GitHubError::Transport(
            "GitHub user response contained an invalid login".into(),
        ));
    }
    Ok(())
}
