//! Error types for GitHub configuration and HTTP transport.
//!
//! All user-facing diagnostic strings are redacted so tokens never leak into logs or replies.

use thiserror::Error;

/// Errors raised during GitHub configuration validation or HTTPS transport.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GitHubError {
    #[error("invalid GitHub configuration: {0}")]
    InvalidConfig(String),
    #[error("GitHub API endpoint rejected: {0}")]
    InvalidEndpoint(String),
    #[error("GitHub HTTP request timed out")]
    Timeout,
    #[error("GitHub API resource not found")]
    NotFound,
    #[error("GitHub API transport error: {0}")]
    Transport(String),
}
