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

/// Descriptor-pinned cleanup handle for a materialized vault config credential file.
///
/// Always removes the credential via [`remove_vault_config_credential`] (`OwnerOnlyDir`
/// traversal + `unlinkat` on a verified regular file), never via path-based `remove_file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedCredentialCleanup {
    runtime_dir: PathBuf,
    isolated_rel: String,
    cred_rel: String,
}

impl MaterializedCredentialCleanup {
    /// Removes the materialized credential file safely via [`remove_vault_config_credential`].
    pub fn remove(&self) -> Result<(), MaterializeError> {
        remove_vault_config_credential(&self.runtime_dir, &self.isolated_rel, &self.cred_rel)
    }
}

/// Paths produced by [`materialize_vault_config_credential`] plus an RAII cleanup guard.
///
/// Dropping this guard before calling [`Self::disarm`] immediately removes the materialized
/// credential file via [`remove_vault_config_credential`] so failed launches never leave
/// plaintext secrets on disk or follow symlinks.
#[derive(Debug)]
pub struct MaterializedCredential {
    config_dir: PathBuf,
    credential_file: PathBuf,
    cleanup: Option<MaterializedCredentialCleanup>,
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

    /// Transfers cleanup ownership to the live session pump and returns the descriptor-pinned
    /// cleanup handle.
    pub fn disarm(mut self) -> MaterializedCredentialCleanup {
        self.cleanup
            .take()
            .expect("MaterializedCredential cleanup handle is present before disarm")
    }
}

impl Drop for MaterializedCredential {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            let _ = cleanup.remove();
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
    let mut config_dir = canon_runtime.clone();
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
        cleanup: Some(MaterializedCredentialCleanup {
            runtime_dir: canon_runtime,
            isolated_rel: isolated_rel.to_owned(),
            cred_rel: cred_rel.to_owned(),
        }),
    })
}

/// Safely removes a previously materialized `<runtime_dir>/<isolated_rel>/<cred_rel>` file if it
/// exists as a regular file beneath owner-only directories (never following symlinks). Every
/// directory hop and the final regular-file unlink execute on open [`OwnerOnlyDir`] descriptors.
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
    let canon_runtime = match runtime_dir.canonicalize() {
        Ok(p) => p,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            return Err(MaterializeError::Io(
                "could not resolve agent runtime directory",
            ));
        }
    };
    let uid = org_platform::fs::effective_uid()
        .map_err(|_| MaterializeError::Io("could not determine effective uid"))?;
    let mut dir = match OwnerOnlyDir::open(&canon_runtime, uid) {
        Ok(d) => d,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            return Err(MaterializeError::Io(
                "agent runtime directory failed owner-only verification",
            ));
        }
    };
    for comp in Path::new(isolated_rel).components() {
        let Component::Normal(seg) = comp else {
            return Err(MaterializeError::InvalidPath(
                "invalid isolated config directory segment",
            ));
        };
        dir = match dir.open_child(seg, uid) {
            Ok(next) => next,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => {
                return Err(MaterializeError::Io(
                    "agent config directory failed owner-only verification",
                ));
            }
        };
    }
    let cred_path = Path::new(cred_rel);
    if let Some(parent) = cred_path.parent() {
        for comp in parent.components() {
            let Component::Normal(seg) = comp else {
                return Err(MaterializeError::InvalidPath(
                    "invalid credential parent segment",
                ));
            };
            dir = match dir.open_child(seg, uid) {
                Ok(next) => next,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(_) => {
                    return Err(MaterializeError::Io(
                        "credential subdirectory failed owner-only verification",
                    ));
                }
            };
        }
    }
    let Some(file_name) = cred_path.file_name() else {
        return Err(MaterializeError::InvalidPath(
            "invalid credential file name",
        ));
    };
    dir.remove_regular_file(file_name).map_err(|_| {
        MaterializeError::Io("refused to remove non-regular or inaccessible credential entry")
    })?;
    Ok(())
}
