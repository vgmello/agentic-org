//! Office-side GitHub integration service (`ADR-0051`).
//!
//! Manages the organization's GitHub agent-account device flow at HQ and encrypted local vault
//! custody under `<office folder>/github/agent.json`.

#![forbid(unsafe_code)]

pub mod connection;

pub use connection::{Clock, GitHubService, SystemClock};
