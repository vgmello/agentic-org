//! Host operating-system adapters for ADR-0047 shared machine-wide local ingress router
//! (`127.0.0.2:443`, `:80`, and UDP `:<dns_port>`).
//!
//! Only host crates (`org-host`, `org-host-setup`, `agentic-org`) link `org-platform-host`;
//! `org-platform` stays strictly `libc`-only (`crates/org-platform/tests/libc_only.rs`).

use std::path::Path;

pub mod render;
mod spec_file;
mod types;
mod validate;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_elevate;
#[cfg(target_os = "macos")]
use macos as native;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod linux;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use linux as native;

#[cfg_attr(
    any(target_os = "macos", all(target_os = "linux", target_env = "gnu")),
    allow(
        dead_code,
        reason = "refusing fallback module is used on unsupported targets and in unit tests"
    )
)]
mod refused;
#[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
use refused as native;

#[cfg(test)]
mod tests;

pub use types::{
    ActivatedListeners, ElevationNoticeTiming, InstallSpec, LocalIngressTarget, PlatformError,
    PlatformStatus, PortConflict, PreflightReport, RootApplySpec, UninstallSpec,
};

/// Runs OS preflight checks (init system, split-DNS support, and `:443`/`:80` conflicts for `target`).
pub fn preflight(target: &LocalIngressTarget) -> Result<PreflightReport, PlatformError> {
    native::preflight(target)
}

/// Checks for conflicting wildcard or colliding TCP listeners on `:443` and `:80` for `target`.
pub fn check_port_conflicts(
    target: &LocalIngressTarget,
) -> Result<Vec<PortConflict>, PlatformError> {
    native::check_port_conflicts(target)
}

/// Installs the single machine-wide OS split-DNS, PID 1 socket activation (TCP `:443`/`:80` +
/// UDP `:<dns_port>`), and Machine Local CA trust.
pub fn install(spec: &InstallSpec) -> Result<(), PlatformError> {
    native::install(spec)
}

/// Cleanly removes OS machine-router artifacts and Machine Local CA trust.
pub fn uninstall(spec: &UninstallSpec) -> Result<(), PlatformError> {
    native::uninstall(spec)
}

/// Reads a `0600` JSON [`RootApplySpec`] file safely from a verified `0700` `state_dir`
/// (`openat` with `O_NOFOLLOW`, `fstat` mode/owner verification, bounded read) and executes the
/// privileged install/uninstall action as root (`euid == 0`).
pub fn apply_root_spec_file(path: &Path) -> Result<(), PlatformError> {
    let spec = spec_file::read_verified_root_spec(path)?;
    native::apply_root_spec(&spec)
}

/// Returns the observed status of OS-level machine-router artifacts for `target`.
pub fn status(
    target: &LocalIngressTarget,
    state_dir: &Path,
) -> Result<PlatformStatus, PlatformError> {
    native::status(target, state_dir)
}

/// Returns the installed Machine Local Root CA public certificate PEM from the OS trust store.
pub fn installed_ca_cert_pem(target: &LocalIngressTarget) -> Option<String> {
    native::installed_ca_cert_pem(target)
}

/// Adopts the PID 1-activated `:443`, `:80`, and optional UDP DNS listeners for
/// `agentic-org domain _router`.
pub fn adopt_activated_listeners() -> Result<ActivatedListeners, PlatformError> {
    native::adopt_activated_listeners()
}

/// Plain-English explanation shown before requesting OS administrator elevation to install the
/// machine-wide local HTTPS router.
pub fn elevation_notice(
    domain: &str,
    enable_cmd: &str,
    disable_cmd: &str,
    timing: ElevationNoticeTiming,
) -> String {
    native::elevation_notice(domain, enable_cmd, disable_cmd, timing)
}
