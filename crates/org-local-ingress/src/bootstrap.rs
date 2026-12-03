//! Portable `enable`, `disable`, `status`, and `doctor` orchestration behind the OS-adapter port
//! trait [`LocalIngressPlatform`] (ADR-0046).

use std::fmt;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{DEFAULT_SLOT, DNS_PORT, LOCAL_DOMAIN, LOOPBACK_IP};

/// Per-instance local-domain identity and slot allocation (`TASK-381`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalIngressTarget {
    /// FQDN served by this instance (`agentic-org.internal` or `<name>.agentic-org.internal`).
    pub domain: String,
    /// Dedicated loopback IPv4 (`127.0.0.<slot>`).
    pub loopback_ip: Ipv4Addr,
    /// Embedded RFC 1035 UDP DNS port (`15350 + slot` or next free port).
    pub dns_port: u16,
    /// Slot number (`2` for `default`, `3..=254` for named instances).
    pub slot: u8,
    /// Optional non-default instance slug (`None` for `default`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
}

impl LocalIngressTarget {
    /// Canonical default-HQ target (`agentic-org.internal`, `127.0.0.2`, DNS `15352`, slot `2`).
    pub fn default_hq() -> Self {
        Self {
            domain: LOCAL_DOMAIN.to_owned(),
            loopback_ip: LOOPBACK_IP,
            dns_port: DNS_PORT,
            slot: DEFAULT_SLOT,
            instance_name: None,
        }
    }
}

fn default_domain() -> String {
    LOCAL_DOMAIN.to_owned()
}
fn default_loopback_ip() -> Ipv4Addr {
    LOOPBACK_IP
}
fn default_dns_port() -> u16 {
    DNS_PORT
}
fn default_slot() -> u8 {
    DEFAULT_SLOT
}

/// A wildcard or colliding TCP listener detected on `:443` or `:80`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortConflict {
    pub port: u16,
    pub address: String,
    pub detail: String,
}

/// Result of preflight validation prior to privileged installation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub ok: bool,
    pub conflicts: Vec<PortConflict>,
    pub issues: Vec<String>,
    pub notes: Vec<String>,
}

/// Inputs passed to the OS adapter to install split-DNS, socket activation, and Local CA trust.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallSpec {
    /// Public Local Root CA certificate PEM (never private keys).
    pub ca_cert_pem: String,
    /// Unprivileged OS account name that runs the FD holder.
    pub target_user: String,
    /// Primary group name of the unprivileged OS account.
    pub target_group: String,
    /// Canonical path to the `agentic-org` executable invoked by PID 1.
    pub agentic_org_bin: PathBuf,
    /// Owner-only Unix socket path served by `agentic-org domain _fd-holder`.
    pub bridge_socket_path: PathBuf,
    /// Optional non-default instance name included in headless `sudo` fallback commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
    /// Target FQDN (`agentic-org.internal` or `<name>.agentic-org.internal`).
    #[serde(default = "default_domain")]
    pub domain: String,
    /// Dedicated loopback IPv4 (`127.0.0.<slot>`).
    #[serde(default = "default_loopback_ip")]
    pub loopback_ip: Ipv4Addr,
    /// Embedded UDP DNS port (`15350 + slot` or next free port).
    #[serde(default = "default_dns_port")]
    pub dns_port: u16,
    /// Slot number (`2` for `default`, `3..=254` for named instances).
    #[serde(default = "default_slot")]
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

/// Inputs passed to the OS adapter for clean teardown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallSpec {
    pub bridge_socket_path: PathBuf,
    /// Optional non-default instance name included in headless `sudo` fallback commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
    /// Target FQDN (`agentic-org.internal` or `<name>.agentic-org.internal`).
    #[serde(default = "default_domain")]
    pub domain: String,
    /// Dedicated loopback IPv4 (`127.0.0.<slot>`).
    #[serde(default = "default_loopback_ip")]
    pub loopback_ip: Ipv4Addr,
    /// Slot number (`2` for `default`, `3..=254` for named instances).
    #[serde(default = "default_slot")]
    pub slot: u8,
}

/// Observed state of the OS-level local-ingress artifacts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformStatus {
    pub dns_configured: bool,
    pub socket_activation_installed: bool,
    pub socket_activation_active: bool,
    pub ca_trusted: bool,
    pub bridge_socket_present: bool,
    pub detail: Vec<String>,
}

/// Structured error returned by OS local-ingress adapters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformError {
    /// Build target or host init/DNS environment is unsupported.
    Unsupported(String),
    /// Preflight checks failed (e.g., wildcard `:443` conflict or missing `systemd-resolved`).
    PreflightFailed(PreflightReport),
    /// Graphical elevation is unavailable; caller should surface `command` for the operator.
    HeadlessFallbackRequired { command: String, reason: String },
    /// Operator cancelled the OS privilege prompt.
    ElevationCancelled,
    /// Any other OS installation/teardown failure.
    Failed(String),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(msg) => write!(f, "local domain unsupported: {msg}"),
            Self::PreflightFailed(report) => {
                let mut parts = report.issues.clone();
                for conflict in &report.conflicts {
                    parts.push(format!(
                        "port {} conflict on {}: {}",
                        conflict.port, conflict.address, conflict.detail
                    ));
                }
                if parts.is_empty() {
                    f.write_str("local domain preflight failed")
                } else {
                    write!(f, "local domain preflight failed: {}", parts.join("; "))
                }
            }
            Self::HeadlessFallbackRequired { command, reason } => write!(
                f,
                "privileged setup requires elevation ({reason}); run: {command}"
            ),
            Self::ElevationCancelled => {
                f.write_str("local domain privilege elevation was cancelled")
            }
            Self::Failed(msg) => write!(f, "local domain operation failed: {msg}"),
        }
    }
}

impl std::error::Error for PlatformError {}

/// One diagnostic check emitted by [`doctor`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// Aggregate result of [`doctor`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub checks: Vec<DoctorCheck>,
}

/// Operating-system adapter boundary implemented in `org-host` / `agentic-org` via
/// `org_platform_host::local_ingress`.
pub trait LocalIngressPlatform {
    fn preflight(&self, target: &LocalIngressTarget) -> Result<PreflightReport, PlatformError>;
    fn install(&self, spec: &InstallSpec) -> Result<(), PlatformError>;
    fn uninstall(&self, spec: &UninstallSpec) -> Result<(), PlatformError>;
    fn status(
        &self,
        target: &LocalIngressTarget,
        bridge_socket_path: &Path,
    ) -> Result<PlatformStatus, PlatformError>;
    fn check_port_conflicts(
        &self,
        target: &LocalIngressTarget,
    ) -> Result<Vec<PortConflict>, PlatformError>;
}

/// Runs preflight (including `:443`/`:80` conflict detection) and installs OS artifacts.
pub fn enable(
    platform: &dyn LocalIngressPlatform,
    spec: &InstallSpec,
) -> Result<PreflightReport, PlatformError> {
    let report = platform.preflight(&spec.target())?;
    if !report.ok || !report.conflicts.is_empty() || !report.issues.is_empty() {
        return Err(PlatformError::PreflightFailed(report));
    }
    platform.install(spec)?;
    Ok(report)
}

/// Tears down all OS-level local-ingress artifacts cleanly.
pub fn disable(
    platform: &dyn LocalIngressPlatform,
    spec: &UninstallSpec,
) -> Result<(), PlatformError> {
    platform.uninstall(spec)
}

/// Queries the OS-level local-ingress installation status.
pub fn status(
    platform: &dyn LocalIngressPlatform,
    target: &LocalIngressTarget,
    bridge_socket_path: &Path,
) -> Result<PlatformStatus, PlatformError> {
    platform.status(target, bridge_socket_path)
}

/// Runs portable diagnostic checks against the OS adapter.
pub fn doctor(
    platform: &dyn LocalIngressPlatform,
    target: &LocalIngressTarget,
    bridge_socket_path: &Path,
) -> DoctorReport {
    let mut checks = Vec::new();

    match platform.check_port_conflicts(target) {
        Ok(conflicts) if conflicts.is_empty() => checks.push(DoctorCheck {
            name: "port_conflicts".to_owned(),
            ok: true,
            detail: format!(
                "no conflicting listeners on {}:443 or :80",
                target.loopback_ip
            ),
        }),
        Ok(conflicts) => {
            let desc = conflicts
                .iter()
                .map(|c| format!("{}:{} ({})", c.address, c.port, c.detail))
                .collect::<Vec<_>>()
                .join(", ");
            checks.push(DoctorCheck {
                name: "port_conflicts".to_owned(),
                ok: false,
                detail: format!("conflicting listeners detected: {desc}"),
            });
        }
        Err(err) => checks.push(DoctorCheck {
            name: "port_conflicts".to_owned(),
            ok: false,
            detail: err.to_string(),
        }),
    }

    match platform.preflight(target) {
        Ok(report) => {
            let ok = report.ok && report.issues.is_empty();
            let detail = if ok {
                if report.notes.is_empty() {
                    "OS prerequisites satisfied".to_owned()
                } else {
                    report.notes.join("; ")
                }
            } else {
                report.issues.join("; ")
            };
            checks.push(DoctorCheck {
                name: "os_preflight".to_owned(),
                ok,
                detail,
            });
        }
        Err(err) => checks.push(DoctorCheck {
            name: "os_preflight".to_owned(),
            ok: false,
            detail: err.to_string(),
        }),
    }

    match platform.status(target, bridge_socket_path) {
        Ok(st) => {
            checks.push(DoctorCheck {
                name: "split_dns".to_owned(),
                ok: st.dns_configured,
                detail: if st.dns_configured {
                    format!("split-DNS routing for {} is installed", target.domain)
                } else {
                    format!("split-DNS routing for {} is not installed", target.domain)
                },
            });
            checks.push(DoctorCheck {
                name: "socket_activation".to_owned(),
                ok: st.socket_activation_installed && st.socket_activation_active,
                detail: format!(
                    "installed={}, active={}, bridge_socket_present={}",
                    st.socket_activation_installed,
                    st.socket_activation_active,
                    st.bridge_socket_present
                ),
            });
            checks.push(DoctorCheck {
                name: "ca_trust".to_owned(),
                ok: st.ca_trusted,
                detail: if st.ca_trusted {
                    "Local Root CA is installed in the system trust store".to_owned()
                } else {
                    "Local Root CA is not installed in the system trust store".to_owned()
                },
            });
        }
        Err(err) => checks.push(DoctorCheck {
            name: "platform_status".to_owned(),
            ok: false,
            detail: err.to_string(),
        }),
    }

    let ok = checks.iter().all(|c| c.ok);
    DoctorReport { ok, checks }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct FakePlatform {
        preflight_report: PreflightReport,
        install_called: Cell<bool>,
        install_err: Option<PlatformError>,
        status_val: PlatformStatus,
    }

    impl LocalIngressPlatform for FakePlatform {
        fn preflight(
            &self,
            _target: &LocalIngressTarget,
        ) -> Result<PreflightReport, PlatformError> {
            Ok(self.preflight_report.clone())
        }

        fn install(&self, _spec: &InstallSpec) -> Result<(), PlatformError> {
            self.install_called.set(true);
            match &self.install_err {
                Some(err) => Err(err.clone()),
                None => Ok(()),
            }
        }

        fn uninstall(&self, _spec: &UninstallSpec) -> Result<(), PlatformError> {
            Ok(())
        }

        fn status(
            &self,
            _target: &LocalIngressTarget,
            _bridge_socket_path: &Path,
        ) -> Result<PlatformStatus, PlatformError> {
            Ok(self.status_val.clone())
        }

        fn check_port_conflicts(
            &self,
            _target: &LocalIngressTarget,
        ) -> Result<Vec<PortConflict>, PlatformError> {
            Ok(self.preflight_report.conflicts.clone())
        }
    }

    fn sample_spec() -> InstallSpec {
        InstallSpec {
            ca_cert_pem: "-----BEGIN CERTIFICATE-----\n".to_owned(),
            target_user: "alice".to_owned(),
            target_group: "alice".to_owned(),
            agentic_org_bin: PathBuf::from("/usr/local/bin/agentic-org"),
            bridge_socket_path: PathBuf::from("/tmp/local-ingress.sock"),
            instance_name: None,
            domain: LOCAL_DOMAIN.to_owned(),
            loopback_ip: LOOPBACK_IP,
            dns_port: DNS_PORT,
            slot: DEFAULT_SLOT,
        }
    }

    #[test]
    fn enable_refuses_install_when_wildcard_443_conflict_exists() {
        let platform = FakePlatform {
            preflight_report: PreflightReport {
                ok: false,
                conflicts: vec![PortConflict {
                    port: 443,
                    address: "0.0.0.0:443".to_owned(),
                    detail: "wildcard listener blocks 127.0.0.2:443".to_owned(),
                }],
                issues: Vec::new(),
                notes: Vec::new(),
            },
            install_called: Cell::new(false),
            install_err: None,
            status_val: PlatformStatus {
                dns_configured: false,
                socket_activation_installed: false,
                socket_activation_active: false,
                ca_trusted: false,
                bridge_socket_present: false,
                detail: Vec::new(),
            },
        };
        let err = enable(&platform, &sample_spec()).unwrap_err();
        assert!(matches!(err, PlatformError::PreflightFailed(_)));
        assert!(!platform.install_called.get());
    }

    #[test]
    fn enable_installs_when_preflight_passes_and_doctor_reports_healthy() {
        let platform = FakePlatform {
            preflight_report: PreflightReport {
                ok: true,
                conflicts: Vec::new(),
                issues: Vec::new(),
                notes: vec!["systemd 259".to_owned()],
            },
            install_called: Cell::new(false),
            install_err: None,
            status_val: PlatformStatus {
                dns_configured: true,
                socket_activation_installed: true,
                socket_activation_active: true,
                ca_trusted: true,
                bridge_socket_present: true,
                detail: Vec::new(),
            },
        };
        enable(&platform, &sample_spec()).unwrap();
        assert!(platform.install_called.get());

        let report = doctor(
            &platform,
            &LocalIngressTarget::default_hq(),
            Path::new("/tmp/local-ingress.sock"),
        );
        assert!(report.ok);
        assert_eq!(report.checks.len(), 5);
    }

    #[test]
    fn enable_propagates_headless_fallback() {
        let platform = FakePlatform {
            preflight_report: PreflightReport {
                ok: true,
                conflicts: Vec::new(),
                issues: Vec::new(),
                notes: Vec::new(),
            },
            install_called: Cell::new(false),
            install_err: Some(PlatformError::HeadlessFallbackRequired {
                command: "sudo agentic-org domain enable".to_owned(),
                reason: "no graphical session".to_owned(),
            }),
            status_val: PlatformStatus {
                dns_configured: false,
                socket_activation_installed: false,
                socket_activation_active: false,
                ca_trusted: false,
                bridge_socket_present: false,
                detail: Vec::new(),
            },
        };
        let err = enable(&platform, &sample_spec()).unwrap_err();
        assert!(matches!(
            err,
            PlatformError::HeadlessFallbackRequired { .. }
        ));
    }
}
