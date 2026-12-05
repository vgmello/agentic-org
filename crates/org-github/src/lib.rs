//! GitHub integration library: SSRF-hardened HTTPS transport behind a consumer-owned
//! [`GitHubHttpClient`] port, URL/slug validators, and untrusted-content sanitization.
//!
//! Strictly excludes chat bridges (`doc-7` #11).

#![forbid(unsafe_code)]

pub mod config;
pub mod error;
pub mod http;
pub mod sanitize;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
#[cfg(test)]
mod tests;

pub use config::{
    validate_html_url, ValidatedApiBaseUrl, ValidatedRepoSlug, DEFAULT_GITHUB_API_BASE_URL,
};
pub use error::GitHubError;
pub use http::{
    GitHubHttpClient, GitHubHttpRequest, GitHubHttpResponse, HttpMethod, SystemGitHubHttpClient,
    DEFAULT_HTTP_TIMEOUT, MAX_GITHUB_HTTP_RESPONSE_BYTES,
};
pub use sanitize::{sanitize_github_body, sanitize_github_meta};
