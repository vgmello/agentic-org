//! Hardened elevation spec-file creation/verification inside the private `0700` `state_dir`
//! (ADR-0047). Zero `unsafe` code: relies strictly on `org_platform::posix::open_at` and
//! `O_NOFOLLOW | O_DIRECTORY | O_CLOEXEC`.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use org_platform::fs::{create_owner_only_dir_all, verify_owner_only_dir};
use org_platform::posix::{effective_uid, open_at};

use super::types::{PlatformError, RootApplySpec};

pub(super) const MAX_SPEC_FILE_BYTES: u64 = 64 * 1024;
const SPEC_RETRY_LIMIT: usize = 16;

static SPEC_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Exclusive `0600` root-apply spec file stored inside the verified private `0700` `state_dir`.
/// Automatically unlinked on drop.
pub(super) struct TempSpecFile(PathBuf);

impl TempSpecFile {
    pub(super) fn write(spec: &RootApplySpec) -> Result<Self, PlatformError> {
        let dir = resolve_private_spec_dir(spec.state_dir())?;
        let json = serde_json::to_vec(spec)
            .map_err(|err| PlatformError::Failed(format!("serialize root spec: {err}")))?;
        if json.len() as u64 > MAX_SPEC_FILE_BYTES {
            return Err(PlatformError::Failed(
                "serialized root apply spec exceeds 64 KiB safety limit".to_owned(),
            ));
        }

        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        for _ in 0..SPEC_RETRY_LIMIT {
            let seq = SPEC_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = dir.join(format!(".local-ingress-spec-{pid}-{nanos}-{seq}.json"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
                .open(&candidate)
            {
                Ok(mut file) => {
                    let guard = Self(candidate);
                    write_and_harden_spec(&mut file, &json)?;
                    return Ok(guard);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(PlatformError::Failed(format!(
                        "failed to create private root spec file: {err}"
                    )));
                }
            }
        }
        Err(PlatformError::Failed(
            "failed to allocate unique private root spec file".to_owned(),
        ))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempSpecFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn resolve_private_spec_dir(state_dir: &Path) -> Result<PathBuf, PlatformError> {
    if !state_dir.is_absolute()
        || state_dir
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(PlatformError::Failed(
            "state_dir must be absolute without `..` components".to_owned(),
        ));
    }
    if state_dir == Path::new("/")
        || state_dir == Path::new("/tmp")
        || state_dir == Path::new("/private/tmp")
    {
        return Err(PlatformError::Failed(
            "refusing to place privileged spec file in shared system directory".to_owned(),
        ));
    }
    create_owner_only_dir_all(state_dir).map_err(|err| {
        PlatformError::Failed(format!(
            "failed to prepare private 0700 spec directory {}: {err}",
            state_dir.display()
        ))
    })?;
    let uid = effective_uid();
    verify_owner_only_dir(state_dir, uid).map_err(|err| {
        PlatformError::Failed(format!(
            "spec directory {} is not a private 0700 directory: {err}",
            state_dir.display()
        ))
    })?;
    Ok(state_dir.to_path_buf())
}

fn write_and_harden_spec(file: &mut File, json: &[u8]) -> Result<(), PlatformError> {
    let meta = file
        .metadata()
        .map_err(|err| PlatformError::Failed(format!("fstat root spec file: {err}")))?;
    if !meta.file_type().is_file() {
        return Err(PlatformError::Failed(
            "root spec entry is not a regular file".to_owned(),
        ));
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|err| PlatformError::Failed(format!("chmod root spec file: {err}")))?;
    file.write_all(json)
        .and_then(|()| file.flush())
        .map_err(|err| PlatformError::Failed(format!("write root spec file: {err}")))
}

/// Opens and validates a `0600` [`RootApplySpec`] file inside a verified `0700` parent directory
/// using descriptor-anchored `openat` + `fstat` checks and a bounded 64 KiB read.
pub(super) fn read_verified_root_spec(path: &Path) -> Result<RootApplySpec, PlatformError> {
    let (parent, file_name) = split_strict_abs_path(path, "root apply spec")?;
    let parent_dir = open_nofollow_dir(parent, "root apply spec parent")?;
    let parent_meta = parent_dir
        .metadata()
        .map_err(|err| PlatformError::Failed(format!("fstat spec parent dir: {err}")))?;
    if !parent_meta.file_type().is_dir() || (parent_meta.permissions().mode() & 0o7777) != 0o700 {
        return Err(PlatformError::Failed(format!(
            "refusing root apply spec: parent directory {} must have mode 0700",
            parent.display()
        )));
    }

    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let fd = open_at(&parent_dir, &file_name, flags, 0).map_err(|err| {
        PlatformError::Failed(format!(
            "failed to open root apply spec {}: {err}",
            path.display()
        ))
    })?;
    let file = File::from(fd);
    let file_meta = file
        .metadata()
        .map_err(|err| PlatformError::Failed(format!("fstat root apply spec: {err}")))?;
    if !file_meta.file_type().is_file() {
        return Err(PlatformError::Failed(
            "refusing root apply spec: entry is not a regular file".to_owned(),
        ));
    }
    if (file_meta.permissions().mode() & 0o7077) != 0 {
        return Err(PlatformError::Failed(
            "refusing root apply spec: file permissions must have (mode & 0o077) == 0 and no special bits"
                .to_owned(),
        ));
    }
    if file_meta.uid() != parent_meta.uid() {
        return Err(PlatformError::Failed(
            "refusing root apply spec: file owner does not match 0700 parent directory owner"
                .to_owned(),
        ));
    }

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
    serde_json::from_slice(&bytes)
        .map_err(|err| PlatformError::Failed(format!("invalid root apply spec JSON: {err}")))
}

/// Returns the non-root owner UID of `state_dir` when it exists as a verified `0700` directory
/// (used on macOS uninstall to target `launchctl asuser <uid> /usr/bin/security`).
#[cfg(target_os = "macos")]
pub(super) fn verified_state_dir_owner_uid(state_dir: &Path) -> Result<Option<u32>, PlatformError> {
    if !state_dir.is_absolute()
        || state_dir
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(PlatformError::Failed(
            "state_dir must be an absolute path without `..` components".to_owned(),
        ));
    }
    let Some(dir) = open_nofollow_dir_optional(state_dir, "local-ingress state_dir")? else {
        return Ok(None);
    };
    let meta = dir
        .metadata()
        .map_err(|err| PlatformError::Failed(format!("fstat state_dir: {err}")))?;
    if !meta.file_type().is_dir()
        || (meta.permissions().mode() & 0o7777) != 0o700
        || meta.uid() == 0
    {
        return Err(PlatformError::Failed(format!(
            "refusing state_dir {}: must be a non-root 0700 directory",
            state_dir.display()
        )));
    }
    Ok(Some(meta.uid()))
}

fn split_strict_abs_path<'a>(
    path: &'a Path,
    field: &str,
) -> Result<(&'a Path, CString), PlatformError> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(PlatformError::Failed(format!(
            "{field} must be an absolute path without `..` components"
        )));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| PlatformError::Failed(format!("{field} has no parent directory")))?;
    let name = path
        .file_name()
        .ok_or_else(|| PlatformError::Failed(format!("{field} has no filename")))?;
    let cname = CString::new(name.as_bytes())
        .map_err(|_| PlatformError::Failed(format!("{field} filename contains NUL")))?;
    Ok((parent, cname))
}

fn open_nofollow_dir(path: &Path, label: &str) -> Result<File, PlatformError> {
    let normalized: PathBuf = path.components().collect();
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(&normalized)
        .map_err(|err| {
            PlatformError::Failed(format!("failed to open {label} {}: {err}", path.display()))
        })
}

#[cfg(target_os = "macos")]
fn open_nofollow_dir_optional(path: &Path, label: &str) -> Result<Option<File>, PlatformError> {
    let normalized: PathBuf = path.components().collect();
    match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(&normalized)
    {
        Ok(dir) => Ok(Some(dir)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(PlatformError::Failed(format!(
            "failed to open {label} {}: {err}",
            path.display()
        ))),
    }
}
