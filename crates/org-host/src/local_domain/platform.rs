//! Host OS local-ingress adapter bridge (`LocalIngressPlatform`, ADR-0047).

use std::path::Path;

use org_local_ingress::bootstrap::{
    InstallSpec, LocalIngressPlatform, LocalIngressTarget, PlatformError, PlatformStatus,
    PortConflict, PreflightReport, UninstallSpec,
};
use org_platform_host::local_ingress as os;

/// Host OS adapter implementing `org_local_ingress::bootstrap::LocalIngressPlatform` via
/// `org_platform_host::local_ingress`.
pub struct HostOsPlatform;

fn map_target(t: &LocalIngressTarget) -> os::LocalIngressTarget {
    os::LocalIngressTarget {
        domain: t.domain.clone(),
        loopback_ip: t.loopback_ip,
        dns_port: t.dns_port,
    }
}

impl LocalIngressPlatform for HostOsPlatform {
    fn preflight(&self, target: &LocalIngressTarget) -> Result<PreflightReport, PlatformError> {
        os::preflight(&map_target(target))
            .map(map_preflight)
            .map_err(map_err)
    }

    fn install(&self, s: &InstallSpec) -> Result<(), PlatformError> {
        os::install(&os::InstallSpec {
            ca_cert_pem: s.ca_cert_pem.clone(),
            target_user: s.target_user.clone(),
            target_group: s.target_group.clone(),
            agentic_org_bin: s.agentic_org_bin.clone(),
            state_dir: s.state_dir.clone(),
            domain: s.domain.clone(),
            loopback_ip: s.loopback_ip,
            dns_port: s.dns_port,
        })
        .map_err(map_err)
    }

    fn uninstall(&self, s: &UninstallSpec) -> Result<(), PlatformError> {
        os::uninstall(&os::UninstallSpec {
            state_dir: s.state_dir.clone(),
            domain: s.domain.clone(),
            loopback_ip: s.loopback_ip,
        })
        .map_err(map_err)
    }

    fn status(
        &self,
        target: &LocalIngressTarget,
        state_dir: &Path,
    ) -> Result<PlatformStatus, PlatformError> {
        os::status(&map_target(target), state_dir)
            .map(|st| PlatformStatus {
                dns_configured: st.dns_configured,
                socket_activation_installed: st.socket_activation_installed,
                socket_activation_active: st.socket_activation_active,
                ca_trusted: st.ca_trusted,
                router_running: st.router_running,
                detail: st.detail,
            })
            .map_err(map_err)
    }

    fn check_port_conflicts(
        &self,
        target: &LocalIngressTarget,
    ) -> Result<Vec<PortConflict>, PlatformError> {
        os::check_port_conflicts(&map_target(target))
            .map(|v| v.into_iter().map(map_conflict).collect())
            .map_err(map_err)
    }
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
