//! Shared data types for the host OS shared machine-wide local-ingress adapters (ADR-0047).
//!
//! Kept separate from `linux.rs`, `macos.rs`, `refused.rs`, and `render.rs` so the module graph
//! inside `org_platform_host::local_ingress` has zero sibling cycles.

use std::fmt;
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Machine-wide shared local-ingress target (`127.0.0.2`, one per machine, ADR-0047).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalIngressTarget {
    pub domain: String,
    pub loopback_ip: Ipv4Addr,
    pub dns_port: u16,
}

impl LocalIngressTarget {
    pub fn machine_default() -> Self {
        Self {
            domain: "agentic-org.internal".to_owned(),
            loopback_ip: Ipv4Addr::new(127, 0, 0, 2),
            dns_port: 15352,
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

/// Public inputs for installing the single machine-wide router (split-DNS, PID 1 socket
/// activation for TCP `:443`/`:80` + UDP `:<dns_port>`, and Machine Local CA trust).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallSpec {
    pub ca_cert_pem: String,
    pub target_user: String,
    pub target_group: String,
    pub agentic_org_bin: PathBuf,
    pub state_dir: PathBuf,
    pub domain: String,
    pub loopback_ip: Ipv4Addr,
    pub dns_port: u16,
}

impl InstallSpec {
    pub fn target(&self) -> LocalIngressTarget {
        LocalIngressTarget {
            domain: self.domain.clone(),
            loopback_ip: self.loopback_ip,
            dns_port: self.dns_port,
        }
    }
}

/// Inputs for cleanly uninstalling the machine-wide local-ingress router.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UninstallSpec {
    pub state_dir: PathBuf,
    pub domain: String,
    pub loopback_ip: Ipv4Addr,
}

/// Serialized privileged helper specification passed to `agentic-org domain _apply-root --spec`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootApplySpec {
    Install(InstallSpec),
    Uninstall(UninstallSpec),
}

impl RootApplySpec {
    pub fn state_dir(&self) -> &Path {
        match self {
            Self::Install(spec) => &spec.state_dir,
            Self::Uninstall(spec) => &spec.state_dir,
        }
    }
}

/// Observed state of the OS-level machine router artifacts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformStatus {
    pub dns_configured: bool,
    pub socket_activation_installed: bool,
    pub socket_activation_active: bool,
    pub ca_trusted: bool,
    pub router_running: bool,
    pub detail: Vec<String>,
}

/// Privileged `:443`, `:80`, and optional UDP DNS listeners adopted from PID 1 socket activation.
pub struct ActivatedListeners {
    pub https: TcpListener,
    pub http: TcpListener,
    pub dns: Option<UdpSocket>,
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
