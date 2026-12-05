//! GitHub integration library: SSRF-hardened HTTPS transport behind a consumer-owned
//! [`GitHubHttpClient`] port, OAuth device flow (`ADR-0051`), URL/slug validators, and
//! untrusted-content sanitization.
//!
//! Strictly excludes chat bridges (`doc-7` #11).

#![forbid(unsafe_code)]

pub mod config;
pub mod device;
pub mod error;
pub mod http;
pub mod sanitize;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
#[cfg(test)]
mod tests;

pub use config::{is_disallowed_ip, validate_html_url, ValidatedRepoSlug};
pub use device::{
    fetch_authenticated_user, poll_device_token, start_device_flow, DeviceCodeStart,
    DeviceFlowFailure, DevicePollOutcome, GitHubUser, DEVICE_GRANT_TYPE, MAX_DEVICE_RESPONSE_BYTES,
    PUBLIC_APP_CLIENT_ID,
};
pub use error::GitHubError;
pub use http::{
    AcceptHeader, Endpoint, GitHubHttpClient, GitHubHttpRequest, GitHubHttpResponse, HttpMethod,
    SystemGitHubHttpClient, DEFAULT_HTTP_TIMEOUT, MAX_GITHUB_HTTP_RESPONSE_BYTES,
};
pub use sanitize::{sanitize_github_body, sanitize_github_meta};
