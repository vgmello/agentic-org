//! Hardened elevation spec-file creation/verification and bridge-socket unlinking (ADR-0046).
//!
//! Single choke-point shared by the Linux and macOS adapters:
//! - Elevation spec files are created exclusively (`O_CREAT | O_EXCL | O_NOFOLLOW`, mode `0600`)
//!   inside a private `0700` directory (never `/tmp`).
//! - `_apply-root` opens the parent directory (`O_DIRECTORY | O_NOFOLLOW`), verifies mode `0700`
//!   via `fstat`, opens the spec file via `openat(O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)`, verifies
//!   via `fstat` that it is a regular file with `(mode & 0o7077) == 0` and matching owner, and
//!   performs a bounded read.
//! - Uninstalling a bridge socket validates the exact basename `"local-ingress.sock"`, zero `..`,
//!   non-root `0700` parent directory, and `S_IFSOCK` via descriptor-anchored `fstatat`/`unlinkat`.

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::{CString, OsStr};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use org_platform::fs::{create_owner_only_dir_all, verify_owner_only_dir};
use org_platform::posix::{effective_uid, open_at};

use super::types::{PlatformError, RootApplySpec};

pub(super) const MAX_SPEC_FILE_BYTES: u64 = 64 * 1024;
const BRIDGE_SOCKET_BASENAME: &str = "local-ingress.sock";
const SPEC_RETRY_LIMIT: usize = 16;

static SPEC_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Exclusive `0600` root-apply spec file stored inside a verified private `0700` directory.
/// Automatically unlinked on drop.
pub(super) struct TempSpecFile(PathBuf);

impl TempSpecFile {
    pub(super) fn write(spec: &RootApplySpec) -> Result<Self, PlatformError> {
        let dir = resolve_private_spec_dir(spec.bridge_socket_path())?;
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

fn resolve_private_spec_dir(bridge_socket_path: &Path) -> Result<PathBuf, PlatformError> {
    if !bridge_socket_path.is_absolute()
        || bridge_socket_path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(PlatformError::Failed(
            "bridge_socket_path must be absolute without `..` components".to_owned(),
        ));
    }
    let dir = bridge_socket_path.parent().ok_or_else(|| {
        PlatformError::Failed("bridge_socket_path has no parent directory".to_owned())
    })?;
    if dir == Path::new("/") || dir == Path::new("/tmp") || dir == Path::new("/private/tmp") {
        return Err(PlatformError::Failed(
            "refusing to place privileged spec file in shared system directory".to_owned(),
        ));
    }
    create_owner_only_dir_all(dir).map_err(|err| {
        PlatformError::Failed(format!(
            "failed to prepare private 0700 spec directory {}: {err}",
            dir.display()
        ))
    })?;
    let uid = effective_uid();
    verify_owner_only_dir(dir, uid).map_err(|err| {
        PlatformError::Failed(format!(
            "spec directory {} is not a private 0700 directory: {err}",
            dir.display()
        ))
    })?;
    Ok(dir.to_path_buf())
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

/// Validates `path` strictly (`local-ingress.sock` in an absolute path without `..`) and returns
/// the non-root owner UID of its verified `0700` parent directory (or `Ok(None)` if the parent
/// directory no longer exists).
#[cfg(target_os = "macos")]
pub(super) fn verified_bridge_owner_uid(path: &Path) -> Result<Option<u32>, PlatformError> {
    let (parent, _cname) = validate_uninstall_bridge_socket_path(path)?;
    let Some(parent_dir) = open_nofollow_dir_optional(parent, "bridge socket parent")? else {
        return Ok(None);
    };
    let parent_meta = parent_dir
        .metadata()
        .map_err(|err| PlatformError::Failed(format!("fstat bridge socket parent dir: {err}")))?;
    if !parent_meta.file_type().is_dir()
        || (parent_meta.permissions().mode() & 0o7777) != 0o700
        || parent_meta.uid() == 0
    {
        return Err(PlatformError::Failed(format!(
            "refusing bridge socket parent {}: must be a non-root 0700 directory",
            parent.display()
        )));
    }
    Ok(Some(parent_meta.uid()))
}

/// Validates and safely unlinks `local-ingress.sock` inside a non-root `0700` directory via
/// descriptor-anchored `fstatat(AT_SYMLINK_NOFOLLOW)` + `unlinkat`.
pub(super) fn safe_remove_bridge_socket(path: &Path) -> Result<(), PlatformError> {
    let (parent, cname) = validate_uninstall_bridge_socket_path(path)?;
    let Some(parent_dir) = open_nofollow_dir_optional(parent, "bridge socket parent")? else {
        return Ok(());
    };
    let parent_meta = parent_dir
        .metadata()
        .map_err(|err| PlatformError::Failed(format!("fstat bridge socket parent dir: {err}")))?;
    if !parent_meta.file_type().is_dir()
        || (parent_meta.permissions().mode() & 0o7777) != 0o700
        || parent_meta.uid() == 0
    {
        return Err(PlatformError::Failed(format!(
            "refusing to unlink bridge socket: parent {} must be a non-root 0700 directory",
            parent.display()
        )));
    }

    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `parent_dir` is an open directory descriptor, `cname` is a NUL-terminated plain
    // basename (`local-ingress.sock`), and `stat` is valid writable storage for `libc::stat`.
    let rc = unsafe {
        libc::fstatat(
            parent_dir.as_raw_fd(),
            cname.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        return if err.kind() == io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(PlatformError::Failed(format!(
                "fstatat bridge socket {}: {err}",
                path.display()
            )))
        };
    }
    // SAFETY: `fstatat` returned 0, so `stat` is initialized.
    let stat = unsafe { stat.assume_init() };
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
        return Err(PlatformError::Failed(format!(
            "refusing to unlink {}: entry is not a Unix domain socket",
            path.display()
        )));
    }
    // SAFETY: `parent_dir` is an open non-root 0700 directory descriptor and `cname` is the
    // verified NUL-terminated basename `local-ingress.sock`; flag 0 never removes a directory.
    if unsafe { libc::unlinkat(parent_dir.as_raw_fd(), cname.as_ptr(), 0) } != 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::NotFound {
            return Err(PlatformError::Failed(format!(
                "unlink bridge socket {}: {err}",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Validates that an uninstall bridge-socket path is absolute, contains zero `..` components,
/// and has exact basename `"local-ingress.sock"`.
pub(super) fn validate_uninstall_bridge_socket_path(
    path: &Path,
) -> Result<(&Path, CString), PlatformError> {
    let (parent, cname) = split_strict_abs_path(path, "bridge_socket_path")?;
    if path.file_name() != Some(OsStr::new(BRIDGE_SOCKET_BASENAME)) {
        return Err(PlatformError::Failed(format!(
            "bridge_socket_path basename must be `{BRIDGE_SOCKET_BASENAME}`"
        )));
    }
    Ok((parent, cname))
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
