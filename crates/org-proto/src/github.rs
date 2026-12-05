//! Wire contract for GitHub organization agent-account connection (`ADR-0051`).
//!
//! All payloads are strictly non-secret: device codes and OAuth tokens never leave the office.

use serde::{Deserialize, Serialize};

use crate::{Call, Empty};

/// Public GitHub App installation URL where owners grant repository access for the agent account.
pub const GITHUB_APP_INSTALL_URL: &str = "https://github.com/apps/agentic-org-hq/installations/new";

/// GitHub user settings page where an owner revokes the OAuth grant after disconnecting.
pub const GITHUB_APPLICATIONS_SETTINGS_URL: &str = "https://github.com/settings/applications";

/// Non-secret connection state of the organization's GitHub agent account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHubConnectionState {
    Disconnected,
    Pending,
    Connected,
}

/// Terminal error recorded when the most recent device flow did not complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHubConnectionError {
    Expired,
    Denied,
    Failed,
}

/// Active device-flow verification details, shown only to the member who started the flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingDeviceFlow {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at: String,
}

/// Non-secret status view of the organization's GitHub agent account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountView {
    pub state: GitHubConnectionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingDeviceFlow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<GitHubConnectionError>,
}

/// Result of `github.connection.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubConnectionStartResult {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at: String,
    pub interval_secs: u64,
}

/// Result of `github.connection.disconnect`: the updated account view plus revocation guidance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubConnectionDisconnectResult {
    #[serde(flatten)]
    pub account: AccountView,
    pub revoke_note: String,
}

/// `github.connection.start`: initiate a device flow at HQ for the organization's agent account.
pub struct GitHubConnectionStart;

impl Call for GitHubConnectionStart {
    const METHOD: &'static str = "github.connection.start";
    type Params = Empty;
    type Result = GitHubConnectionStartResult;
}

/// `github.connection.status`: inspect (and at most once per interval, advance) the agent account
/// connection.
pub struct GitHubConnectionStatus;

impl Call for GitHubConnectionStatus {
    const METHOD: &'static str = "github.connection.status";
    type Params = Empty;
    type Result = AccountView;
}

/// `github.connection.disconnect`: cancel any pending flow and delete the stored agent credential.
pub struct GitHubConnectionDisconnect;

impl Call for GitHubConnectionDisconnect {
    const METHOD: &'static str = "github.connection.disconnect";
    type Params = Empty;
    type Result = GitHubConnectionDisconnectResult;
}
