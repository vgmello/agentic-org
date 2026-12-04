//! Unprivileged machine-wide local ingress state (`state.json`) and per-HQ route registry
//! (`routes/<slug>.json`) under `<app_base>/local-ingress/` (ADR-0047).
//!
//! All reads use `open_nofollow_ro` with strict size bounds, `0600` regular-file verification,
//! and owner-UID checks; all writes are atomic (`0600` temp + `fsync` + `rename`).

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{validate_instance_slug, DNS_PORT, LOCAL_DOMAIN, WEB_INGRESS_SOCKET_NAME};

pub const STATE_FILE: &str = "state.json";
pub const ROUTES_DIR: &str = "routes";
pub const TLS_DIR: &str = "tls";
pub const CA_PEM_FILE: &str = "ca.pem";
pub const LEAF_CHAIN_PEM_FILE: &str = "leaf-chain.pem";

pub const MAX_STATE_FILE_BYTES: u64 = 16 * 1024;
pub const MAX_ROUTE_FILE_BYTES: u64 = 8 * 1024;

/// Active TLS / domain provider for the machine-wide local ingress router.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IngressProviderKind {
    /// v1 offline Local Root CA + embedded RFC 1035 DNS (`*.agentic-org.internal`).
    Internal,
    /// v2 cloud-assisted zero-CA Let's Encrypt ACME (`*.<machine-id>.local.agenticorghq.com`).
    CloudAcme,
}

/// Machine-wide shared local ingress configuration persisted at
/// `<app_base>/local-ingress/state.json` (`0600`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineIngressState {
    pub enabled: bool,
    pub provider: IngressProviderKind,
    pub base_domain: String,
    pub machine_id: String,
    pub dns_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf_spki_sha256: Option<String>,
}

impl MachineIngressState {
    pub fn internal_default(machine_id: String, dns_port: u16) -> Self {
        Self {
            enabled: true,
            provider: IngressProviderKind::Internal,
            base_domain: LOCAL_DOMAIN.to_owned(),
            machine_id,
            dns_port: if dns_port == 0 { DNS_PORT } else { dns_port },
            ca_fingerprint: None,
            leaf_spki_sha256: None,
        }
    }
}

/// Per-HQ route registration persisted atomically at
/// `<app_base>/local-ingress/routes/<instance_name>.json` (`0600`).
///
/// Canonical hostname (`<instance_name>.<base_domain>`) is derived dynamically from
/// [`MachineIngressState::base_domain`] rather than hardcoded here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HqRouteEntry {
    pub instance_id: String,
    pub instance_name: String,
    pub upstream_socket: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_http_url: Option<String>,
}

/// Path to `<state_dir>/state.json`.
pub fn state_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_FILE)
}

/// Path to `<state_dir>/routes`.
pub fn routes_dir(state_dir: &Path) -> PathBuf {
    state_dir.join(ROUTES_DIR)
}

/// Path to `<state_dir>/tls` (public certificate PEMs only; zero private keys).
pub fn tls_dir(state_dir: &Path) -> PathBuf {
    state_dir.join(TLS_DIR)
}

/// Strict anti-SSRF validation for an HQ's `upstream_socket` path (`ADR-0047` §2.4):
/// - must be absolute with zero `..` traversal components,
/// - exact filename must be `web-ingress.sock` (never `host.sock` or office IPC sockets),
/// - parent directory must exist, be `0700` owned by `expected_uid`, and not be a symlink,
/// - if the socket entry exists, it must be a real Unix socket (never a symlink) with mode `0600`
///   owned by `expected_uid`.
pub fn validate_upstream_socket_path(path: &Path, expected_uid: u32) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("upstream_socket must be an absolute path".to_owned());
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("upstream_socket must not contain '..'".to_owned());
    }
    if path.file_name().and_then(|n| n.to_str()) != Some(WEB_INGRESS_SOCKET_NAME) {
        return Err(format!(
            "upstream_socket basename must be {WEB_INGRESS_SOCKET_NAME:?}"
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| "upstream_socket must have a parent directory".to_owned())?;
    org_platform::fs::verify_owner_only_dir(parent, expected_uid)
        .map_err(|err| format!("upstream_socket parent unsafe: {err}"))?;
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_socket() {
                return Err("upstream_socket is not a Unix domain socket".to_owned());
            }
            if meta.uid() != expected_uid || (meta.mode() & 0o7777) != 0o600 {
                return Err(
                    "upstream_socket must be mode 0600 owned by the service user".to_owned(),
                );
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("cannot inspect upstream_socket: {err}")),
    }
}

/// Atomically persists `<state_dir>/state.json` (`0600`) inside a verified `0700` `state_dir`.
pub fn save_state(state_dir: &Path, state: &MachineIngressState) -> io::Result<()> {
    org_platform::fs::create_owner_only_dir_all(state_dir)?;
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    write_atomic_owner_only(&state_path(state_dir), &bytes)
}

/// Reads and verifies `<state_dir>/state.json` (`0700` dir, `0600` same-UID regular file,
/// `O_NOFOLLOW`, bounded `<= 16 KiB`). Returns `Ok(None)` when absent.
pub fn load_state(state_dir: &Path, expected_uid: u32) -> io::Result<Option<MachineIngressState>> {
    let path = state_path(state_dir);
    let Some(bytes) =
        read_verified_json_file(state_dir, &path, expected_uid, MAX_STATE_FILE_BYTES)?
    else {
        return Ok(None);
    };
    let parsed: MachineIngressState = serde_json::from_slice(&bytes)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(Some(parsed))
}

/// Registers (or updates) an HQ route atomically at `<state_dir>/routes/<slug>.json` (`0600`)
/// with zero OS privilege elevation.
pub fn register_route(
    state_dir: &Path,
    entry: &HqRouteEntry,
    expected_uid: u32,
) -> Result<(), String> {
    let slug = validate_instance_slug(&entry.instance_name)?;
    if entry.instance_id.trim().is_empty() {
        return Err("route instance_id must not be empty".to_owned());
    }
    validate_upstream_socket_path(&entry.upstream_socket, expected_uid)?;
    let dir = routes_dir(state_dir);
    org_platform::fs::create_owner_only_dir_all(&dir)
        .map_err(|err| format!("create routes dir: {err}"))?;
    org_platform::fs::verify_owner_only_dir(&dir, expected_uid)
        .map_err(|err| format!("verify routes dir: {err}"))?;
    let mut canonical = entry.clone();
    canonical.instance_name = slug.clone();
    let bytes =
        serde_json::to_vec_pretty(&canonical).map_err(|err| format!("serialize route: {err}"))?;
    write_atomic_owner_only(&dir.join(format!("{slug}.json")), &bytes)
        .map_err(|err| format!("write route file: {err}"))
}

/// Removes an HQ's route file from `<state_dir>/routes/` (idempotent if already absent).
pub fn unregister_route(state_dir: &Path, instance_name: &str) -> io::Result<()> {
    let slug = validate_instance_slug(instance_name)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    let path = routes_dir(state_dir).join(format!("{slug}.json"));
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Loads and validates one route entry by DNS label `slug`, enforcing `O_NOFOLLOW`, `0600`
/// same-UID ownership, `<= 8 KiB` size bound, and anti-SSRF `upstream_socket` checks.
pub fn load_route(
    state_dir: &Path,
    slug: &str,
    expected_uid: u32,
) -> io::Result<Option<HqRouteEntry>> {
    let Ok(clean_slug) = validate_instance_slug(slug) else {
        return Ok(None);
    };
    let dir = routes_dir(state_dir);
    let path = dir.join(format!("{clean_slug}.json"));
    let Some(bytes) = read_verified_json_file(&dir, &path, expected_uid, MAX_ROUTE_FILE_BYTES)?
    else {
        return Ok(None);
    };
    let entry: HqRouteEntry = serde_json::from_slice(&bytes)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    if entry.instance_name != clean_slug {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "route instance_name does not match filename",
        ));
    }
    validate_upstream_socket_path(&entry.upstream_socket, expected_uid)
        .map_err(|err| io::Error::new(io::ErrorKind::PermissionDenied, err))?;
    Ok(Some(entry))
}

/// Lists all valid registered HQ routes sorted by `instance_name`, skipping tampered or unreadable
/// entries safely.
pub fn list_routes(state_dir: &Path, expected_uid: u32) -> io::Result<Vec<HqRouteEntry>> {
    let dir = routes_dir(state_dir);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    org_platform::fs::verify_owner_only_dir(&dir, expected_uid)?;
    let mut routes = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(slug) = name.strip_suffix(".json") else {
            continue;
        };
        if let Ok(Some(route)) = load_route(state_dir, slug, expected_uid) {
            routes.push(route);
        }
    }
    routes.sort_by(|a, b| a.instance_name.cmp(&b.instance_name));
    Ok(routes)
}

fn read_verified_json_file(
    parent_dir: &Path,
    path: &Path,
    expected_uid: u32,
    max_bytes: u64,
) -> io::Result<Option<Vec<u8>>> {
    if !parent_dir.exists() {
        return Ok(None);
    }
    org_platform::fs::verify_owner_only_dir(parent_dir, expected_uid)?;
    let mut file = match org_platform::fs::open_nofollow_ro(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "registry path is not a regular file",
        ));
    }
    if meta.uid() != expected_uid || (meta.mode() & 0o7777) != 0o600 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "registry file ownership or mode is unsafe",
        ));
    }
    if meta.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "registry file exceeds size limit",
        ));
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.by_ref().take(max_bytes + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "registry file exceeds size limit",
        ));
    }
    Ok(Some(buf))
}

fn write_atomic_owner_only(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no filename"))?;
    static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    org_platform::fs::write_owner_only_file(&tmp, bytes)?;
    if let Err(err) = fs::File::open(&tmp).and_then(|f| f.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_registry_roundtrips_and_blocks_ssrf_and_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("local-ingress");
        let run_dir = tmp.path().join("inst-run");
        org_platform::fs::create_owner_only_dir_all(&run_dir).unwrap();
        let uid = org_platform::posix::effective_uid();

        let state = MachineIngressState::internal_default("k7m2p9x4q8n3w5v1".to_owned(), 15352);
        save_state(&state_dir, &state).unwrap();
        assert_eq!(load_state(&state_dir, uid).unwrap(), Some(state));

        let good_sock = run_dir.join(WEB_INGRESS_SOCKET_NAME);
        let entry = HqRouteEntry {
            instance_id: "inst_1".to_owned(),
            instance_name: "default".to_owned(),
            upstream_socket: good_sock.clone(),
            legacy_http_url: Some("http://127.0.0.1:7420".to_owned()),
        };
        register_route(&state_dir, &entry, uid).unwrap();
        assert_eq!(
            load_route(&state_dir, "default", uid).unwrap(),
            Some(entry.clone())
        );
        assert_eq!(list_routes(&state_dir, uid).unwrap(), vec![entry]);

        // Reject SSRF targeting host.sock or path traversal.
        let bad_host_sock = HqRouteEntry {
            instance_id: "inst_2".to_owned(),
            instance_name: "lab".to_owned(),
            upstream_socket: run_dir.join("host.sock"),
            legacy_http_url: None,
        };
        assert!(register_route(&state_dir, &bad_host_sock, uid).is_err());

        let bad_traversal = HqRouteEntry {
            instance_id: "inst_2".to_owned(),
            instance_name: "lab".to_owned(),
            upstream_socket: run_dir.join("../inst-run/web-ingress.sock"),
            legacy_http_url: None,
        };
        assert!(register_route(&state_dir, &bad_traversal, uid).is_err());

        // Loose mode (0644) on route file fails closed.
        let route_file = routes_dir(&state_dir).join("default.json");
        fs::set_permissions(&route_file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_route(&state_dir, "default", uid).is_err());
        fs::set_permissions(&route_file, fs::Permissions::from_mode(0o600)).unwrap();

        unregister_route(&state_dir, "default").unwrap();
        assert!(list_routes(&state_dir, uid).unwrap().is_empty());
    }
}
