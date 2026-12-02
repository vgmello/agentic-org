//! Host operating-system adapters for ADR-0046 local domain & HTTPS ingress
//! (`https://agentic-org.internal`).
//!
//! Only host crates (`org-host`, `agentic-org`) link `org-platform-host`; `org-platform` stays
//! strictly `libc`-only (`crates/org-platform/tests/libc_only.rs`).

use std::io::Read;
use std::path::Path;

use org_platform::fs::open_nofollow_ro;

pub mod render;
mod types;

#[cfg(target_os = "macos")]
mod macos;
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
    ActivatedListeners, InstallSpec, PlatformError, PlatformStatus, PortConflict, PreflightReport,
    RootApplySpec, UninstallSpec,
};

const MAX_SPEC_FILE_BYTES: u64 = 64 * 1024;

/// Runs OS preflight checks (init system, split-DNS support, and wildcard `:443`/`:80` conflicts).
pub fn preflight() -> Result<PreflightReport, PlatformError> {
    native::preflight()
}

/// Checks for conflicting wildcard or colliding TCP listeners on `:443` and `:80`.
pub fn check_port_conflicts() -> Result<Vec<PortConflict>, PlatformError> {
    native::check_port_conflicts()
}

/// Installs OS split-DNS, PID 1 socket activation, and system/Firefox CA trust (elevating if
/// non-root, or returning `HeadlessFallbackRequired` when no GUI agent is available).
pub fn install(spec: &InstallSpec) -> Result<(), PlatformError> {
    native::install(spec)
}

/// Cleanly removes all OS local-ingress artifacts and CA trust.
pub fn uninstall(spec: &UninstallSpec) -> Result<(), PlatformError> {
    native::uninstall(spec)
}

/// Reads a `0600` JSON [`RootApplySpec`] file safely (`O_NOFOLLOW`, bounded read) and executes
/// the privileged install/uninstall action as root (`euid == 0`).
pub fn apply_root_spec_file(path: &Path) -> Result<(), PlatformError> {
    let file = open_nofollow_ro(path).map_err(|err| {
        PlatformError::Failed(format!(
            "failed to open root apply spec {}: {err}",
            path.display()
        ))
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_SPEC_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| {
            PlatformError::Failed(format!(
                "failed to read root apply spec {}: {err}",
                path.display()
            ))
        })?;
    if bytes.len() as u64 > MAX_SPEC_FILE_BYTES {
        return Err(PlatformError::Failed(
            "root apply spec exceeds 64 KiB safety limit".to_owned(),
        ));
    }
    let spec: RootApplySpec = serde_json::from_slice(&bytes)
        .map_err(|err| PlatformError::Failed(format!("invalid root apply spec JSON: {err}")))?;
    native::apply_root_spec(&spec)
}

/// Returns the observed status of OS-level local-ingress artifacts.
pub fn status(bridge_socket_path: &Path) -> Result<PlatformStatus, PlatformError> {
    native::status(bridge_socket_path)
}

/// Returns the installed Local Root CA public certificate PEM from the OS trust store, if present.
pub fn installed_ca_cert_pem() -> Option<String> {
    native::installed_ca_cert_pem()
}

/// Adopts the PID 1-activated `:443` and `:80` TCP listeners (`LISTEN_FDS` on Linux,
/// `launch_activate_socket` on macOS) for `agentic-org domain _fd-holder`.
pub fn adopt_activated_listeners() -> Result<ActivatedListeners, PlatformError> {
    native::adopt_activated_listeners()
}
