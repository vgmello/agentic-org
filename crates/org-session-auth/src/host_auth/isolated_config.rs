//! Isolated per-agent private runtime config directory preparation for host-auth runtimes
//! (`TASK-456`).
//!
//! Keeps transcripts, history, and mutable state strictly inside `<agent_home>/<subdir>/`
//! (e.g. `<agent_home>/.codex/` with `CODEX_HOME` pointed there) while copy-isolating only the
//! declared host credential files (e.g. `auth.json`) read-only from host `$HOME/<subdir>/`.
//!
//! Security invariants (fail-closed):
//! - Never grants or implies write access to shared host `$HOME/<subdir>`.
//! - Refuses symlinks, path traversal, NUL bytes, FIFOs/devices, foreign ownership, or
//!   group/world-writable permissions on both host source entries and private destination entries.
//! - Rejects any symlink directly inside `<agent_home>/<subdir>` (preventing `sessions ->
//!   ~/.codex/sessions` redirection) and pre-creates `sessions/` via descriptor-pinned
//!   [`OwnerOnlyDir`].
//! - Cleans up stale staged credential files whenever host auth is inactive or the host
//!   credential file is absent, without deleting agent transcripts.

use std::ffi::OsStr;
use std::io::{self, ErrorKind, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use org_agent_runtime::SpecPath;
use org_platform::fs::{
    effective_uid, open_directory_beneath, open_regular_beneath, write_regular_beneath,
    OwnerOnlyDir, ELOOP,
};
use zeroize::Zeroizing;

/// Upper bound on any single staged host credential file (256 KiB).
pub(crate) const MAX_HOST_AUTH_FILE_BYTES: u64 = 256 * 1024;

/// Prepares `<agent_home>/<host_config_subdir>` using process `$HOME` as the host home.
pub fn prepare_isolated_private_config_dir_from_env(
    agent_home: &Path,
    host_config_subdir: &str,
    config_credential_files: &[&str],
    allow_host_auth: bool,
) -> io::Result<Option<SpecPath>> {
    let host_home = std::env::var_os("HOME").map(PathBuf::from);
    prepare_isolated_private_config_dir(
        agent_home,
        host_home.as_deref(),
        host_config_subdir,
        config_credential_files,
        allow_host_auth,
    )
}

/// Prepares `<agent_home>/<host_config_subdir>` for a runtime that declares
/// `isolates_host_config_in_private_home`.
///
/// - When `allow_host_auth` is `true`, creates/verifies `<agent_home>/<host_config_subdir>`
///   (`0700`) and its `sessions/` subdirectory (`0700`), rejects any symlink inside it, copies
///   each existing regular file in `config_credential_files` from `<host_home>/<subdir>` into
///   the private directory (`0600`, bounded read, `O_NOFOLLOW`), removes any stale private copy
///   whose host source is absent, and returns `Ok(Some(SpecPath(<agent_home>/<subdir>)))`.
/// - When `allow_host_auth` is `false`, validates `<agent_home>/<host_config_subdir>` (if
///   present) against symlinks and removes any stale staged credential files, returning
///   `Ok(None)`.
pub fn prepare_isolated_private_config_dir(
    agent_home: &Path,
    host_home: Option<&Path>,
    host_config_subdir: &str,
    config_credential_files: &[&str],
    allow_host_auth: bool,
) -> io::Result<Option<SpecPath>> {
    validate_single_dir_name(host_config_subdir)?;
    for &rel in config_credential_files {
        validate_relative_file_path(rel)?;
    }

    if !allow_host_auth {
        cleanup_isolated_private_credentials(
            agent_home,
            host_config_subdir,
            config_credential_files,
        )?;
        return Ok(None);
    }

    let uid = effective_uid()?;
    let (home_dir, canon_home) = open_verified_agent_home(agent_home, uid)?;
    let private_cfg_dir = home_dir.open_or_create_child(OsStr::new(host_config_subdir), uid)?;
    let private_cfg_canon = canon_home.join(host_config_subdir);

    verify_no_symlinks_recursive(&private_cfg_canon)?;
    let _sessions_dir = private_cfg_dir.open_or_create_child(OsStr::new("sessions"), uid)?;
    verify_optional_child_dir(&private_cfg_dir, OsStr::new("archived_sessions"), uid)?;

    let host_cfg =
        resolve_verified_host_config_dir(host_home, host_config_subdir, &canon_home, uid)?;
    match host_cfg {
        Some(canon_host_cfg) => {
            for &rel in config_credential_files {
                sync_host_credential_file(
                    &canon_host_cfg,
                    &private_cfg_dir,
                    &private_cfg_canon,
                    Path::new(rel),
                    uid,
                )?;
            }
        }
        None => {
            for &rel in config_credential_files {
                remove_private_credential_file(
                    &private_cfg_dir,
                    &private_cfg_canon,
                    Path::new(rel),
                    uid,
                )?;
            }
        }
    }

    let spec = SpecPath::try_from(private_cfg_canon.to_string_lossy().as_ref()).map_err(|_| {
        io::Error::new(
            ErrorKind::InvalidInput,
            "private runtime config directory path is not a valid SpecPath",
        )
    })?;
    Ok(Some(spec))
}

/// Validates `<agent_home>/<host_config_subdir>` (if present) against symlinks and removes any
/// previously staged private credential files while preserving agent transcripts (`sessions/`).
pub fn cleanup_isolated_private_credentials(
    agent_home: &Path,
    host_config_subdir: &str,
    config_credential_files: &[&str],
) -> io::Result<()> {
    validate_single_dir_name(host_config_subdir)?;
    for &rel in config_credential_files {
        validate_relative_file_path(rel)?;
    }

    let uid = effective_uid()?;
    let (home_dir, canon_home) = open_verified_agent_home(agent_home, uid)?;
    let private_cfg_dir = match home_dir.open_child(OsStr::new(host_config_subdir), uid) {
        Ok(dir) => dir,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let private_cfg_canon = canon_home.join(host_config_subdir);
    verify_no_symlinks_recursive(&private_cfg_canon)?;
    verify_optional_child_dir(&private_cfg_dir, OsStr::new("sessions"), uid)?;
    verify_optional_child_dir(&private_cfg_dir, OsStr::new("archived_sessions"), uid)?;

    for &rel in config_credential_files {
        remove_private_credential_file(&private_cfg_dir, &private_cfg_canon, Path::new(rel), uid)?;
    }
    Ok(())
}

fn open_verified_agent_home(agent_home: &Path, uid: u32) -> io::Result<(OwnerOnlyDir, PathBuf)> {
    if !agent_home.is_absolute() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "agent home path must be absolute",
        ));
    }
    // Open unresolved first (stripping trailing `/` inside `OwnerOnlyDir::open`) so a symlink at
    // `agent_home` itself is rejected before canonicalizing system ancestor aliases like `/var`.
    let _unresolved = OwnerOnlyDir::open(agent_home, uid)?;
    let canon_home = agent_home.canonicalize()?;
    let home_dir = OwnerOnlyDir::open(&canon_home, uid)?;
    Ok((home_dir, canon_home))
}

fn resolve_verified_host_config_dir(
    host_home: Option<&Path>,
    subdir: &str,
    canon_agent_home: &Path,
    uid: u32,
) -> io::Result<Option<PathBuf>> {
    let Some(host_home) = host_home else {
        return Ok(None);
    };
    if !host_home.is_absolute() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "host HOME path must be absolute",
        ));
    }
    let canon_host_home = match host_home.canonicalize() {
        Ok(path) => path,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let dir_handle = match open_directory_beneath(&canon_host_home, Path::new(subdir)) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let meta = dir_handle.metadata()?;
    verify_host_metadata(&meta, uid, "host runtime config directory")?;
    let canon_host_cfg = canon_host_home.join(subdir);
    if canon_host_cfg.starts_with(canon_agent_home) || canon_agent_home.starts_with(&canon_host_cfg)
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "host runtime config directory must not overlap agent private home",
        ));
    }
    Ok(Some(canon_host_cfg))
}

fn sync_host_credential_file(
    canon_host_cfg: &Path,
    private_cfg_dir: &OwnerOnlyDir,
    private_cfg_canon: &Path,
    rel: &Path,
    uid: u32,
) -> io::Result<()> {
    let file = match open_regular_beneath(canon_host_cfg, rel) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return remove_private_credential_file(private_cfg_dir, private_cfg_canon, rel, uid);
        }
        Err(err) => return Err(err),
    };
    let meta = file.metadata()?;
    verify_host_metadata(&meta, uid, "host runtime credential file")?;
    let bytes = read_bounded_secret(file, MAX_HOST_AUTH_FILE_BYTES)?;
    ensure_relative_parent_dirs(private_cfg_dir, rel, uid)?;
    write_regular_beneath(private_cfg_canon, rel, &bytes)
}

fn verify_host_metadata(meta: &std::fs::Metadata, uid: u32, label: &str) -> io::Result<()> {
    if meta.uid() != uid {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            format!("{label} is not owned by the effective account"),
        ));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            format!("{label} must not be group- or world-writable"),
        ));
    }
    Ok(())
}

fn read_bounded_secret(file: std::fs::File, limit: u64) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut buf = Zeroizing::new(Vec::new());
    file.take(limit.saturating_add(1)).read_to_end(&mut buf)?;
    if (buf.len() as u64) > limit {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "host runtime credential file exceeds maximum allowed size",
        ));
    }
    Ok(buf)
}

fn ensure_relative_parent_dirs(root: &OwnerOnlyDir, rel: &Path, uid: u32) -> io::Result<()> {
    let mut parents: Vec<&OsStr> = rel
        .components()
        .filter_map(|comp| match comp {
            Component::Normal(seg) => Some(seg),
            _ => None,
        })
        .collect();
    if parents.len() <= 1 {
        return Ok(());
    }
    parents.pop();
    let mut cur = root.open_or_create_child(parents[0], uid)?;
    for seg in &parents[1..] {
        cur = cur.open_or_create_child(seg, uid)?;
    }
    Ok(())
}

fn remove_private_credential_file(
    private_cfg_dir: &OwnerOnlyDir,
    private_cfg_canon: &Path,
    rel: &Path,
    uid: u32,
) -> io::Result<()> {
    let segments: Vec<&OsStr> = rel
        .components()
        .filter_map(|comp| match comp {
            Component::Normal(seg) => Some(seg),
            _ => None,
        })
        .collect();
    if segments.len() > 1 {
        let mut cur = match private_cfg_dir.open_child(segments[0], uid) {
            Ok(dir) => dir,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        for seg in &segments[1..segments.len() - 1] {
            cur = match cur.open_child(seg, uid) {
                Ok(dir) => dir,
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
                Err(err) => return Err(err),
            };
        }
    }
    let target = private_cfg_canon.join(rel);
    let meta = match std::fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if meta.file_type().is_symlink() {
        return Err(io::Error::from_raw_os_error(ELOOP));
    }
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "staged private credential path is not a regular file",
        ));
    }
    match std::fs::remove_file(&target) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn verify_optional_child_dir(parent: &OwnerOnlyDir, name: &OsStr, uid: u32) -> io::Result<()> {
    match parent.open_child(name, uid) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Bounded recursive traversal limits for `<agent_home>/<host_config_subdir>` symlink checks.
const MAX_CONFIG_WALK_DEPTH: usize = 16;
const MAX_CONFIG_WALK_ENTRIES: usize = 16_384;

fn verify_no_symlinks_recursive(root: &Path) -> io::Result<()> {
    let root_meta = std::fs::symlink_metadata(root)?;
    if root_meta.file_type().is_symlink() {
        return Err(io::Error::from_raw_os_error(ELOOP));
    }
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut visited_entries: usize = 0;
    while let Some((dir, depth)) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            visited_entries += 1;
            if visited_entries > MAX_CONFIG_WALK_ENTRIES {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "private runtime config directory exceeds symlink verification entry limit",
                ));
            }
            let entry = entry?;
            let path = entry.path();
            let ft = std::fs::symlink_metadata(&path)?.file_type();
            if ft.is_symlink() {
                return Err(io::Error::from_raw_os_error(ELOOP));
            }
            if ft.is_dir() {
                if depth >= MAX_CONFIG_WALK_DEPTH {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "private runtime config directory exceeds symlink verification depth limit",
                    ));
                }
                stack.push((path, depth + 1));
            }
        }
    }
    Ok(())
}

fn validate_single_dir_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.contains(['/', '\\', '\0', '*', '?', '[', ']'])
        || matches!(name, "." | "..")
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "runtime config subdir must be a single plain directory name",
        ));
    }
    let mut comps = Path::new(name).components();
    if !matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "runtime config subdir must be a single plain directory name",
        ));
    }
    Ok(())
}

fn validate_relative_file_path(rel: &str) -> io::Result<()> {
    if rel.is_empty() || rel.ends_with('/') || rel.contains(['\\', '\0', '*', '?', '[', ']']) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "runtime credential file path must be a plain relative path",
        ));
    }
    let path = Path::new(rel);
    if path.is_absolute()
        || !path
            .components()
            .all(|comp| matches!(comp, Component::Normal(_)))
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "runtime credential file path must contain plain segments only",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "isolated_config_tests.rs"]
mod tests;
