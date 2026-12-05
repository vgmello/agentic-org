//! Portable machine-wide router `enable`, `uninstall`, `status`, and `doctor` orchestration
//! behind the OS-adapter port trait [`LocalIngressPlatform`] (ADR-0047).

use std::fmt;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{DNS_PORT, LOCAL_DOMAIN, LOOPBACK_IP};

/// Machine-wide shared local ingress router target (`127.0.0.2`, one per machine, ADR-0047).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalIngressTarget {
    /// Base apex domain served by the machine router (e.g. `agentic-org.internal`).
    pub domain: String,
    /// Fixed dedicated loopback IPv4 (`127.0.0.2`).
    pub loopback_ip: Ipv4Addr,
    /// Single embedded RFC 1035 UDP DNS port (`15352` or next free port).
    pub dns_port: u16,
}

impl LocalIngressTarget {
    /// Canonical offline machine-router target (`agentic-org.internal`, `127.0.0.2`, DNS `15352`).
    pub fn machine_default() -> Self {
        Self {
            domain: LOCAL_DOMAIN.to_owned(),
            loopback_ip: LOOPBACK_IP,
            dns_port: DNS_PORT,
        }
    }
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

/// Inputs passed to the OS adapter to install the single machine-wide router (split-DNS,
/// PID 1 socket activation for TCP `:443`/`:80` + UDP `:<dns_port>`, and Local CA trust).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallSpec {
    /// Public Machine Local Root CA certificate PEM (never private keys).
    pub ca_cert_pem: String,
    /// Unprivileged OS account name that runs `agentic-org domain _router`.
    pub target_user: String,
    /// Primary group name of the unprivileged OS account.
    pub target_group: String,
    /// Canonical path to the `agentic-org` executable invoked by PID 1.
    pub agentic_org_bin: PathBuf,
    /// Absolute path to `<app_base>/local-ingress` passed via `--state-dir` to `_router`.
    pub state_dir: PathBuf,
    /// Base domain (`agentic-org.internal`).
    pub domain: String,
    /// Dedicated loopback IPv4 (`127.0.0.2`).
    pub loopback_ip: Ipv4Addr,
    /// Single machine UDP DNS port (`15352` or auto-selected free port).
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

/// Inputs passed to the OS adapter to cleanly uninstall the machine-wide router.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UninstallSpec {
    /// Absolute path to `<app_base>/local-ingress` (used to verify owner UID).
    pub state_dir: PathBuf,
    /// Base domain (`agentic-org.internal`).
    pub domain: String,
    /// Dedicated loopback IPv4 (`127.0.0.2`).
    pub loopback_ip: Ipv4Addr,
}

/// Observed state of the OS-level machine router artifacts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformStatus {
    pub dns_configured: bool,
    pub socket_activation_installed: bool,
    pub socket_activation_active: bool,
    pub ca_trusted: bool,
    pub router_running: bool,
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

/// Operating-system adapter boundary implemented in `agentic-org` / `org-host-setup` via
/// `org_platform_host::local_ingress`.
pub trait LocalIngressPlatform {
    fn preflight(&self, target: &LocalIngressTarget) -> Result<PreflightReport, PlatformError>;
    fn install(&self, spec: &InstallSpec) -> Result<(), PlatformError>;
    fn uninstall(&self, spec: &UninstallSpec) -> Result<(), PlatformError>;
    fn status(
        &self,
        target: &LocalIngressTarget,
        state_dir: &Path,
    ) -> Result<PlatformStatus, PlatformError>;
    fn check_port_conflicts(
        &self,
        target: &LocalIngressTarget,
    ) -> Result<Vec<PortConflict>, PlatformError>;
}

/// Runs preflight (including `:443`/`:80` conflict detection) and installs the machine router.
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

/// Tears down all OS-level machine router artifacts cleanly.
pub fn disable(
    platform: &dyn LocalIngressPlatform,
    spec: &UninstallSpec,
) -> Result<(), PlatformError> {
    platform.uninstall(spec)
}

/// Queries the OS-level machine router status.
pub fn status(
    platform: &dyn LocalIngressPlatform,
    target: &LocalIngressTarget,
    state_dir: &Path,
) -> Result<PlatformStatus, PlatformError> {
    platform.status(target, state_dir)
}

/// Runs portable diagnostic checks against the OS adapter.
pub fn doctor(
    platform: &dyn LocalIngressPlatform,
    target: &LocalIngressTarget,
    state_dir: &Path,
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

    match platform.status(target, state_dir) {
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
                name: "machine_router".to_owned(),
                ok: st.socket_activation_installed && st.socket_activation_active,
                detail: format!(
                    "installed={}, active={}, router_running={}",
                    st.socket_activation_installed, st.socket_activation_active, st.router_running
                ),
            });
            checks.push(DoctorCheck {
                name: "ca_trust".to_owned(),
                ok: st.ca_trusted,
                detail: if st.ca_trusted {
                    "Machine Local Root CA is installed in the system trust store".to_owned()
                } else {
                    "Machine Local Root CA is not installed in the system trust store".to_owned()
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
            _state_dir: &Path,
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
            ca_cert_pem: "-----BEGIN CERTIFICATE-----\nFAKE\n-----END CERTIFICATE-----\n"
                .to_owned(),
            target_user: "alice".to_owned(),
            target_group: "staff".to_owned(),
            agentic_org_bin: PathBuf::from("/usr/local/bin/agentic-org"),
            state_dir: PathBuf::from(
                "/Users/alice/Library/Application Support/agentic-org/local-ingress",
            ),
            domain: LOCAL_DOMAIN.to_owned(),
            loopback_ip: LOOPBACK_IP,
            dns_port: DNS_PORT,
        }
    }

    #[test]
    fn enable_blocks_install_when_preflight_reports_conflicts() {
        let platform = FakePlatform {
            preflight_report: PreflightReport {
                ok: false,
                conflicts: vec![PortConflict {
                    port: 443,
                    address: "0.0.0.0".to_owned(),
                    detail: "nginx".to_owned(),
                }],
                issues: Vec::new(),
                notes: Vec::new(),
            },
            install_called: Cell::new(false),
            install_err: None,
            status_val: PlatformStatus::default(),
        };
        let err = enable(&platform, &sample_spec()).unwrap_err();
        assert!(matches!(err, PlatformError::PreflightFailed(_)));
        assert!(!platform.install_called.get());
    }

    #[test]
    fn doctor_reports_all_healthy_checks() {
        let platform = FakePlatform {
            preflight_report: PreflightReport {
                ok: true,
                conflicts: Vec::new(),
                issues: Vec::new(),
                notes: vec!["ready".to_owned()],
            },
            install_called: Cell::new(false),
            install_err: None,
            status_val: PlatformStatus {
                dns_configured: true,
                socket_activation_installed: true,
                socket_activation_active: true,
                ca_trusted: true,
                router_running: true,
                detail: Vec::new(),
            },
        };
        let report = doctor(
            &platform,
            &LocalIngressTarget::machine_default(),
            Path::new("/tmp/local-ingress"),
        );
        assert!(report.ok);
        assert_eq!(report.checks.len(), 5);
    }
}
