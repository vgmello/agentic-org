//! Host OS local-ingress adapter bridge (`LocalIngressPlatform`) and OS install/uninstall helpers.

use std::path::Path;

use org_local_ingress::bootstrap::{
    self, InstallSpec, LocalIngressPlatform, PlatformError, PlatformStatus, PortConflict,
    PreflightReport, UninstallSpec,
};
use org_proto::{ApiError, ErrorCode};

use org_platform_host::local_ingress as os;

/// Host OS adapter implementing `org_local_ingress::bootstrap::LocalIngressPlatform` via
/// `org_platform_host::local_ingress`.
pub struct HostOsPlatform;

impl LocalIngressPlatform for HostOsPlatform {
    fn preflight(&self) -> Result<PreflightReport, PlatformError> {
        os::preflight().map(map_preflight).map_err(map_err)
    }

    fn install(&self, s: &InstallSpec) -> Result<(), PlatformError> {
        os::install(&os::InstallSpec {
            ca_cert_pem: s.ca_cert_pem.clone(),
            target_user: s.target_user.clone(),
            target_group: s.target_group.clone(),
            agentic_org_bin: s.agentic_org_bin.clone(),
            bridge_socket_path: s.bridge_socket_path.clone(),
            instance_name: s.instance_name.clone(),
        })
        .map_err(map_err)
    }

    fn uninstall(&self, s: &UninstallSpec) -> Result<(), PlatformError> {
        os::uninstall(&os::UninstallSpec {
            bridge_socket_path: s.bridge_socket_path.clone(),
            instance_name: s.instance_name.clone(),
        })
        .map_err(map_err)
    }

    fn status(&self, bridge: &Path) -> Result<PlatformStatus, PlatformError> {
        os::status(bridge)
            .map(|st| PlatformStatus {
                dns_configured: st.dns_configured,
                socket_activation_installed: st.socket_activation_installed,
                socket_activation_active: st.socket_activation_active,
                ca_trusted: st.ca_trusted,
                bridge_socket_present: st.bridge_socket_present,
                detail: st.detail,
            })
            .map_err(map_err)
    }

    fn check_port_conflicts(&self) -> Result<Vec<PortConflict>, PlatformError> {
        os::check_port_conflicts()
            .map(|v| v.into_iter().map(map_conflict).collect())
            .map_err(map_err)
    }
}

pub(super) fn install_os_artifacts(
    ca_cert_pem: String,
    bridge_socket_path: &Path,
    instance_name: Option<String>,
) -> Result<Option<(String, String)>, ApiError> {
    let (target_user, target_group) = current_account_user_group()?;
    let agentic_org_bin = std::env::current_exe().map_err(|e| {
        ApiError::new(
            ErrorCode::Unavailable,
            format!("cannot resolve agentic-org executable: {e}"),
        )
    })?;
    let spec = InstallSpec {
        ca_cert_pem,
        target_user,
        target_group,
        agentic_org_bin,
        bridge_socket_path: bridge_socket_path.to_path_buf(),
        instance_name,
    };
    match bootstrap::enable(&HostOsPlatform, &spec) {
        Ok(_) => Ok(None),
        Err(PlatformError::HeadlessFallbackRequired { command, reason }) => {
            Ok(Some((command, reason)))
        }
        Err(err @ PlatformError::PreflightFailed(_)) => {
            Err(ApiError::new(ErrorCode::Conflict, err.to_string()))
        }
        Err(PlatformError::ElevationCancelled) => Err(ApiError::new(
            ErrorCode::Conflict,
            "privilege elevation was cancelled",
        )),
        Err(err) => Err(ApiError::new(ErrorCode::Unavailable, err.to_string())),
    }
}

pub(super) fn uninstall_os_artifacts(
    bridge_socket_path: &Path,
    instance_name: Option<String>,
) -> (Option<String>, Vec<String>) {
    let spec = UninstallSpec {
        bridge_socket_path: bridge_socket_path.to_path_buf(),
        instance_name,
    };
    match bootstrap::disable(&HostOsPlatform, &spec) {
        Ok(()) => (None, Vec::new()),
        Err(PlatformError::HeadlessFallbackRequired { command, reason }) => {
            (Some(command), vec![reason])
        }
        Err(err) => (None, vec![err.to_string()]),
    }
}

pub(super) fn current_account_user_group() -> Result<(String, String), ApiError> {
    let err = |msg| ApiError::new(ErrorCode::Unavailable, msg);
    let entry = org_platform::posix::account_by_uid(org_platform::posix::effective_uid())
        .map_err(|_| err("cannot inspect OS user account"))?
        .ok_or_else(|| err("OS user account not found"))?;
    let user = entry
        .name
        .and_then(|n| n.into_string().ok())
        .ok_or_else(|| err("OS username is not UTF-8"))?;
    let group = std::process::Command::new("/usr/bin/id")
        .arg("-gn")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|g| !g.is_empty())
        .unwrap_or_else(|| entry.gid.to_string());
    Ok((user, group))
}

fn map_conflict(c: os::PortConflict) -> PortConflict {
    PortConflict {
        port: c.port,
        address: c.address,
        detail: c.detail,
    }
}

fn map_preflight(r: os::PreflightReport) -> PreflightReport {
    PreflightReport {
        ok: r.ok,
        conflicts: r.conflicts.into_iter().map(map_conflict).collect(),
        issues: r.issues,
        notes: r.notes,
    }
}

fn map_err(err: os::PlatformError) -> PlatformError {
    use os::PlatformError as Src;
    match err {
        Src::Unsupported(s) => PlatformError::Unsupported(s),
        Src::PreflightFailed(r) => PlatformError::PreflightFailed(map_preflight(r)),
        Src::HeadlessFallbackRequired { command, reason } => {
            PlatformError::HeadlessFallbackRequired { command, reason }
        }
        Src::ElevationCancelled => PlatformError::ElevationCancelled,
        Src::Failed(s) => PlatformError::Failed(s),
    }
}
