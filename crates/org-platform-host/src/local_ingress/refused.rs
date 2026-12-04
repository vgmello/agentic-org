//! Refusing local-ingress adapter compiled on every target and selected on unsupported OSes.

use std::path::Path;

use super::types::{
    ActivatedListeners, ElevationNoticeTiming, InstallSpec, LocalIngressTarget, PlatformError,
    PlatformStatus, PortConflict, PreflightReport, RootApplySpec, UninstallSpec,
};

fn unsupported() -> PlatformError {
    PlatformError::Unsupported(format!(
        "local domain ingress is not supported on {} in this release",
        std::env::consts::OS
    ))
}

pub(super) fn preflight(_target: &LocalIngressTarget) -> Result<PreflightReport, PlatformError> {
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

pub(super) fn status(
    _target: &LocalIngressTarget,
    _state_dir: &Path,
) -> Result<PlatformStatus, PlatformError> {
    Err(unsupported())
}

pub(super) fn installed_ca_cert_pem(_target: &LocalIngressTarget) -> Option<String> {
    None
}

pub(super) fn check_port_conflicts(
    _target: &LocalIngressTarget,
) -> Result<Vec<PortConflict>, PlatformError> {
    Err(unsupported())
}

pub(super) fn adopt_activated_listeners() -> Result<ActivatedListeners, PlatformError> {
    Err(unsupported())
}

pub(super) fn elevation_notice(
    domain: &str,
    enable_cmd: &str,
    disable_cmd: &str,
    timing: ElevationNoticeTiming,
) -> String {
    let lead = match timing {
        ElevationNoticeTiming::BeforeChoice => format!(
            "If you choose https://{domain}, your system will ask for administrator approval next."
        ),
        ElevationNoticeTiming::DirectEnable => {
            "Your system will ask for administrator approval next.".to_owned()
        }
    };
    format!(
        "{lead}\n\
         To make https://{domain} work with trusted HTTPS and no port numbers, Agentic Org configures local split-DNS, installs one shared local HTTPS router for this machine, and trusts a Machine Local Root CA.\n\
         Administrator approval is needed only once per machine (additional HQs register with zero prompts). Agentic Org never sees your password: your OS handles it.\n\
         You can change this later with `{enable_cmd}` or `{disable_cmd}` (and in Settings -> Domains)."
    )
}
