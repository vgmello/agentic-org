//! Refusing local-ingress adapter compiled on every target and selected on unsupported OSes.

use std::path::Path;

use super::types::{
    ActivatedListeners, InstallSpec, PlatformError, PlatformStatus, PortConflict, PreflightReport,
    RootApplySpec, UninstallSpec,
};

fn unsupported() -> PlatformError {
    PlatformError::Unsupported(format!(
        "local domain ingress is not supported on {} in this release",
        std::env::consts::OS
    ))
}

pub(super) fn preflight() -> Result<PreflightReport, PlatformError> {
    Err(unsupported())
}

pub(super) fn install(_spec: &InstallSpec) -> Result<(), PlatformError> {
    Err(unsupported())
}

pub(super) fn uninstall(_spec: &UninstallSpec) -> Result<(), PlatformError> {
    Err(unsupported())
}

pub(super) fn apply_root_spec(_spec: &RootApplySpec) -> Result<(), PlatformError> {
    Err(unsupported())
}

pub(super) fn status(_bridge_socket_path: &Path) -> Result<PlatformStatus, PlatformError> {
    Err(unsupported())
}

pub(super) fn installed_ca_cert_pem() -> Option<String> {
    None
}

pub(super) fn check_port_conflicts() -> Result<Vec<PortConflict>, PlatformError> {
    Err(unsupported())
}

pub(super) fn adopt_activated_listeners() -> Result<ActivatedListeners, PlatformError> {
    Err(unsupported())
}
