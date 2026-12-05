//! Single security choke-point for materializing file-backed vault credentials (e.g. Agy's
//! `antigravity-cli/antigravity-oauth-token`) into an agent's own isolated config directory
//! with owner-only `0700`/`0600` permissions, symlink refusal, and RAII cleanup.

use std::path::{Component, Path, PathBuf};

use org_platform::fs::OwnerOnlyDir;

/// Upper bound on a materialized file-backed vault credential.
pub const MAX_VAULT_CONFIG_CRED_BYTES: usize = 64 * 1024;

/// Failure materializing or removing a per-agent vault config credential file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaterializeError {
    InvalidPath(&'static str),
    InvalidSecret(&'static str),
    Io(&'static str),
}

impl std::fmt::Display for MaterializeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPath(msg) | Self::InvalidSecret(msg) | Self::Io(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for MaterializeError {}

/// Paths produced by [`materialize_vault_config_credential`] plus an RAII cleanup guard.
///
/// Dropping this guard before calling [`Self::disarm`] immediately unlinks the materialized
/// credential file so failed launches never leave plaintext secrets on disk.
#[derive(Debug)]
pub struct MaterializedCredential {
    config_dir: PathBuf,
    credential_file: PathBuf,
    cleanup_on_drop: bool,
}

impl MaterializedCredential {
    /// Canonical path to the agent's isolated config directory (e.g. `<runtime_dir>/gemini`).
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// Canonical path to the materialized `0600` credential file.
    pub fn credential_file(&self) -> &Path {
        &self.credential_file
    }

    /// Transfers cleanup ownership to the live session pump and returns the materialized file path.
    pub fn disarm(mut self) -> PathBuf {
        self.cleanup_on_drop = false;
        self.credential_file.clone()
    }
}

impl Drop for MaterializedCredential {
    fn drop(&mut self) {
        if self.cleanup_on_drop {
            let _ = std::fs::remove_file(&self.credential_file);
        }
    }
}

/// Validates that `rel` is a non-empty plain relative path containing only normal segments
/// (no `.`, `..`, root, or prefix components).
pub fn is_plain_relative_path(rel: &str) -> bool {
    let p = Path::new(rel);
    !rel.is_empty() && !p.is_absolute() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Materializes `secret` into `<runtime_dir>/<isolated_rel>/<cred_rel>` with owner-only `0700`
/// parent directories and an atomically written `0600` regular file (`O_NOFOLLOW`, no symlink
/// traversal at any segment beneath `runtime_dir`).
pub fn materialize_vault_config_credential(
    runtime_dir: &Path,
    isolated_rel: &str,
    cred_rel: &str,
    secret: &[u8],
) -> Result<MaterializedCredential, MaterializeError> {
    if !is_plain_relative_path(isolated_rel) || !is_plain_relative_path(cred_rel) {
        return Err(MaterializeError::InvalidPath(
            "invalid relative vault config credential path",
        ));
    }
    if secret.is_empty() || secret.len() > MAX_VAULT_CONFIG_CRED_BYTES {
        return Err(MaterializeError::InvalidSecret(
            "vault config credential is empty or exceeds size limit",
        ));
    }
    let uid = org_platform::fs::effective_uid()
        .map_err(|_| MaterializeError::Io("could not determine effective uid"))?;
    let canon_runtime = runtime_dir
        .canonicalize()
        .map_err(|_| MaterializeError::Io("could not resolve agent runtime directory"))?;

    let mut dir = OwnerOnlyDir::open(&canon_runtime, uid).map_err(|_| {
        MaterializeError::Io("agent runtime directory failed owner-only verification")
    })?;
    let mut config_dir = canon_runtime;
    for comp in Path::new(isolated_rel).components() {
        let Component::Normal(seg) = comp else {
            return Err(MaterializeError::InvalidPath(
                "invalid isolated config directory segment",
            ));
        };
        dir = dir.open_or_create_child(seg, uid).map_err(|_| {
            MaterializeError::Io(
                "could not prepare owner-only agent config directory (symlink or permissions error)",
            )
        })?;
        config_dir.push(seg);
    }

    let cred_path = Path::new(cred_rel);
    if let Some(parent) = cred_path.parent() {
        for comp in parent.components() {
            let Component::Normal(seg) = comp else {
                return Err(MaterializeError::InvalidPath(
                    "invalid credential parent segment",
                ));
            };
            dir = dir.open_or_create_child(seg, uid).map_err(|_| {
                MaterializeError::Io(
                    "could not prepare owner-only credential subdirectory (symlink or permissions error)",
                )
            })?;
        }
    }
    drop(dir);

    org_platform::fs::write_regular_beneath(&config_dir, cred_path, secret).map_err(|_| {
        MaterializeError::Io(
            "could not write owner-only agent credential file (symlink or permissions error)",
        )
    })?;

    let credential_file = config_dir.join(cred_path);
    Ok(MaterializedCredential {
        config_dir,
        credential_file,
        cleanup_on_drop: true,
    })
}

/// Safely removes a previously materialized `<runtime_dir>/<isolated_rel>/<cred_rel>` file if it
/// exists as a regular file beneath owner-only directories (never following symlinks).
pub fn remove_vault_config_credential(
    runtime_dir: &Path,
    isolated_rel: &str,
    cred_rel: &str,
) -> Result<(), MaterializeError> {
    if !is_plain_relative_path(isolated_rel) || !is_plain_relative_path(cred_rel) {
        return Err(MaterializeError::InvalidPath(
            "invalid relative vault config credential path",
        ));
    }
    let Ok(canon_runtime) = runtime_dir.canonicalize() else {
        return Ok(());
    };
    let uid = org_platform::fs::effective_uid()
        .map_err(|_| MaterializeError::Io("could not determine effective uid"))?;
    let Ok(mut dir) = OwnerOnlyDir::open(&canon_runtime, uid) else {
        return Ok(());
    };
    let mut full = canon_runtime;
    for comp in Path::new(isolated_rel).components() {
        let Component::Normal(seg) = comp else {
            return Ok(());
        };
        let Ok(next) = dir.open_child(seg, uid) else {
            return Ok(());
        };
        dir = next;
        full.push(seg);
    }
    let cred_path = Path::new(cred_rel);
    if let Some(parent) = cred_path.parent() {
        for comp in parent.components() {
            let Component::Normal(seg) = comp else {
                return Ok(());
            };
            let Ok(next) = dir.open_child(seg, uid) else {
                return Ok(());
            };
            dir = next;
            full.push(seg);
        }
    }
    let Some(file_name) = cred_path.file_name() else {
        return Ok(());
    };
    full.push(file_name);
    let Ok(meta) = std::fs::symlink_metadata(&full) else {
        return Ok(());
    };
    if meta.file_type().is_file() {
        let _ = std::fs::remove_file(&full);
    }
    Ok(())
}
