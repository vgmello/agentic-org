//! Shared data types for the host OS local-ingress adapters (ADR-0046).
//!
//! Kept separate from `linux.rs`, `macos.rs`, `refused.rs`, and `render.rs` so the module graph
//! inside `org_platform_host::local_ingress` has zero sibling cycles.

use std::fmt;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Per-instance target identity and slot allocation for OS local-ingress adapters (`TASK-381`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalIngressTarget {
    pub domain: String,
    pub loopback_ip: Ipv4Addr,
    pub dns_port: u16,
    pub slot: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
}

impl LocalIngressTarget {
    pub fn default_hq() -> Self {
        Self {
            domain: "agentic-org.internal".to_owned(),
            loopback_ip: Ipv4Addr::new(127, 0, 0, 2),
            dns_port: 15352,
            slot: 2,
            instance_name: None,
        }
    }
}

/// Whether an elevation reassurance notice is shown before an interactive domain choice
/// ("If you choose https://..., ...") or immediately before direct enablement (`--local-domain`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElevationNoticeTiming {
    BeforeChoice,
    DirectEnable,
}

/// A wildcard or colliding TCP listener detected on `:443` or `:80`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortConflict {
    pub port: u16,
    pub address: String,
    pub detail: String,
}

/// Result of OS-level preflight validation prior to privileged installation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub ok: bool,
    pub conflicts: Vec<PortConflict>,
    pub issues: Vec<String>,
    pub notes: Vec<String>,
}

/// Public inputs for installing OS-level split-DNS, PID 1 socket activation, and CA trust.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallSpec {
    pub ca_cert_pem: String,
    pub target_user: String,
    pub target_group: String,
    pub agentic_org_bin: PathBuf,
    pub bridge_socket_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
    pub domain: String,
    pub loopback_ip: Ipv4Addr,
    pub dns_port: u16,
    pub slot: u8,
}

impl InstallSpec {
    pub fn target(&self) -> LocalIngressTarget {
        LocalIngressTarget {
            domain: self.domain.clone(),
            loopback_ip: self.loopback_ip,
            dns_port: self.dns_port,
            slot: self.slot,
            instance_name: self.instance_name.clone(),
        }
    }
}

/// Inputs for tearing down OS-level local-ingress artifacts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UninstallSpec {
    pub bridge_socket_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
    pub domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loopback_ip: Option<Ipv4Addr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u8>,
}

impl UninstallSpec {
    /// Builds a target for instance-keyed artifact paths (units, plists, resolver, CA PEM).
    /// When `slot`/`loopback_ip` are `None` (unverified offline teardown), loopback/dummy-link
    /// removal is skipped while instance-keyed files are still safely removed.
    pub fn target_for_artifacts(&self) -> LocalIngressTarget {
        let slot = self
            .slot
            .unwrap_or(if self.instance_name.is_some() { 3 } else { 2 });
        let loopback_ip = self
            .loopback_ip
            .unwrap_or_else(|| Ipv4Addr::new(127, 0, 0, slot));
        LocalIngressTarget {
            domain: self.domain.clone(),
            loopback_ip,
            dns_port: 15350 + u16::from(slot),
            slot,
            instance_name: self.instance_name.clone(),
        }
    }
}

/// Serialized privileged helper specification passed to `agentic-org domain _apply-root --spec`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootApplySpec {
    Install(InstallSpec),
    Uninstall(UninstallSpec),
}

impl RootApplySpec {
    pub fn bridge_socket_path(&self) -> &std::path::Path {
        match self {
            Self::Install(spec) => &spec.bridge_socket_path,
            Self::Uninstall(spec) => &spec.bridge_socket_path,
        }
    }

    pub fn instance_name(&self) -> Option<&str> {
        match self {
            Self::Install(spec) => spec.instance_name.as_deref(),
            Self::Uninstall(spec) => spec.instance_name.as_deref(),
        }
    }
}

/// Observed state of the OS-level local-ingress artifacts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformStatus {
    pub dns_configured: bool,
    pub socket_activation_installed: bool,
    pub socket_activation_active: bool,
    pub ca_trusted: bool,
    pub bridge_socket_present: bool,
    pub detail: Vec<String>,
}

/// Privileged `:443` and `:80` listeners adopted from PID 1 socket activation.
pub struct ActivatedListeners {
    pub https: TcpListener,
    pub http: TcpListener,
}

/// Structured error returned by the host OS local-ingress adapters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformError {
    Unsupported(String),
    PreflightFailed(PreflightReport),
    HeadlessFallbackRequired { command: String, reason: String },
    ElevationCancelled,
    Failed(String),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(msg) => write!(f, "local ingress unsupported: {msg}"),
            Self::PreflightFailed(report) => {
                let mut parts = report.issues.clone();
                for conflict in &report.conflicts {
                    parts.push(format!(
                        "port {} conflict on {}: {}",
                        conflict.port, conflict.address, conflict.detail
                    ));
                }
                write!(f, "local ingress preflight failed: {}", parts.join("; "))
            }
            Self::HeadlessFallbackRequired { command, reason } => write!(
                f,
                "privileged setup requires elevation ({reason}); run: {command}"
            ),
            Self::ElevationCancelled => {
                f.write_str("privilege elevation was cancelled by the user")
            }
            Self::Failed(msg) => write!(f, "local ingress operation failed: {msg}"),
        }
    }
}

impl std::error::Error for PlatformError {}
