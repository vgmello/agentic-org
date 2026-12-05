//! Durable flushes, exclusive renames and filesystem checks.
//!
//! Linux host design section 4, `fs`. The consumers are `org-host` (the instance
//! registry, the release store, the host database, the writer marker, the recovery
//! package export), `org-office` (durable publication), and `org-client` (the agent spool).
//! Each keeps its policy: what is flushed and when, which
//! names are renamed, what a refusal means to a person. This module only asks the
//! system, and takes plain data (a descriptor, C strings, a path to name in a refusal).
//!
//! # Systems
//!
//! - macOS: `F_FULLFSYNC`, `renamex_np` and `renameatx_np` with `RENAME_EXCL`,
//!   CoreFoundation's name comparison. An instance root has no filesystem rule.
//! - GNU/Linux: `fsync`, `renameat2` with `RENAME_NOREPLACE`, and the instance-root
//!   rules: no case-folding directory on the path, and a root on ext4, XFS without
//!   case-insensitive names, Btrfs, F2FS or overlayfs.
//! - Every other Unix target: each function returns the `fs` refusal
//!   ([`crate::Refused`], as an [`io::ErrorKind::Unsupported`] error where the function
//!   returns `io::Result`).
//!
//! The `open(2)` flags and error numbers below come from `libc` and exist on every
//! Unix target, so they have no adapter.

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

#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
mod beneath;
#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
mod shared;
#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
mod tree;

#[cfg(all(
    test,
    any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))
))]
mod adapter_tests;

#[cfg(any(test, feature = "test-support"))]
pub mod testing;

use crate::Refused;
use std::ffi::{CStr, OsStr, OsString};
use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

/// `open(2)`: fail instead of blocking (on a FIFO or a device).
pub const O_NONBLOCK: i32 = libc::O_NONBLOCK;
/// `open(2)`: fail with [`ELOOP`] when the last path component is a symbolic link.
pub const O_NOFOLLOW: i32 = libc::O_NOFOLLOW;
/// `open(2)`: close the descriptor in a program this process starts.
pub const O_CLOEXEC: i32 = libc::O_CLOEXEC;
/// The error number of an [`O_NOFOLLOW`] open that met a symbolic link.
pub const ELOOP: i32 = libc::ELOOP;
/// The error number of a call that would block.
pub const EAGAIN: i32 = libc::EAGAIN;

/// Flush `file`'s data and metadata to the storage device itself: `File::sync_all`,
/// and on macOS then `F_FULLFSYNC`, which also empties the drive's write cache. A
/// failure of either step is returned; a failed full flush is never downgraded. (On
/// macOS `sync_all` is itself a device flush, so the device is flushed twice per call,
/// as the host's and the office's own copies of this code did before they moved here.)
pub fn full_sync(file: &File) -> io::Result<()> {
    native::full_sync(file)
}

/// Rename the entry `from` of the directory `from_dir` to `to` in `to_dir`, never
/// replacing an entry that is already there (`EEXIST`, as
/// [`io::ErrorKind::AlreadyExists`]). A filesystem that cannot rename exclusively
/// refuses: the system's error is returned, and nothing is linked and unlinked instead.
pub fn rename_noreplace_at(
    from_dir: &File,
    from: &CStr,
    to_dir: &File,
    to: &CStr,
) -> io::Result<()> {
    native::rename_noreplace_at(from_dir, from, to_dir, to)
}

/// [`rename_noreplace_at`] for two paths, each absolute or relative to the working
/// directory.
pub fn rename_noreplace(from: &CStr, to: &CStr) -> io::Result<()> {
    native::rename_noreplace(from, to)
}

/// Set this thread's `errno`. `readdir` reports the end of a directory and a failure
/// the same way, so its callers clear `errno` before each call.
pub fn set_errno(value: i32) -> io::Result<()> {
    native::set_errno(value)
}

/// The device and inode numbers of a `stat` result, each as the `u64` that
/// `std::os::unix::fs::MetadataExt` reports for the same file (`st_dev` is narrower and
/// signed on macOS).
pub fn device_and_inode(stat: &libc::stat) -> io::Result<(u64, u64)> {
    native::device_and_inode(stat)
}

/// Why a directory cannot hold what the consumer wants to keep in it.
#[derive(Debug)]
pub enum FilesystemRefusal {
    /// This build target has no adapter; nothing was probed.
    Unsupported(Refused),
    /// The directory folds the case of the names in it.
    CaseInsensitive(PathBuf),
    /// The directory is on a filesystem outside the supported set. `kind` is the
    /// system's number for the filesystem type.
    UnsupportedFilesystem { path: PathBuf, kind: u64 },
    /// The directory is on a memory filesystem, which does not persist.
    MemoryBacked { path: PathBuf, kind: u64 },
    /// A probe of the directory failed, so nothing is known about it.
    Probe {
        path: PathBuf,
        probe: &'static str,
        source: io::Error,
    },
}

impl fmt::Display for FilesystemRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(refused) => refused.fmt(f),
            Self::CaseInsensitive(path) => {
                write!(f, "{} is a case-insensitive directory", path.display())
            }
            Self::UnsupportedFilesystem { path, kind } => write!(
                f,
                "{} is on an unsupported filesystem (type {kind:#x})",
                path.display()
            ),
            Self::MemoryBacked { path, kind } => write!(
                f,
                "{} is on a memory filesystem (type {kind:#x})",
                path.display()
            ),
            Self::Probe {
                path,
                probe,
                source,
            } => write!(f, "cannot probe {} with {probe}: {source}", path.display()),
        }
    }
}

impl std::error::Error for FilesystemRefusal {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unsupported(refused) => Some(refused),
            Self::Probe { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Check one directory on the way to an instance root. The consumer walks from `/` to
/// the root and calls this for each directory it opens: `dir` is the open directory,
/// `path` names it in a refusal, and `root` is true for the root itself, or for the
/// existing parent a new root is about to be created in.
///
/// GNU/Linux refuses a case-folding directory anywhere on the path
/// (`FS_IOC_GETFLAGS`), and for the root a filesystem other than ext4, XFS, Btrfs, F2FS
/// or overlayfs (`fstatfs`) and an XFS with case-insensitive names
/// (`XFS_IOC_FSGEOMETRY`); a probe that fails refuses. macOS has no rule here: its
/// volumes may fold case, and the consumer compares names with
/// `org_platform_host::names::paths_may_alias`.
pub fn check_instance_root(dir: &File, path: &Path, root: bool) -> Result<(), FilesystemRefusal> {
    native::check_instance_root(dir, path, root)
}

/// Require that `dir` is on a filesystem that persists. GNU/Linux refuses `tmpfs`,
/// `ramfs` and `hugetlbfs`. macOS has no such check and accepts every directory.
pub fn require_disk(dir: &File, path: &Path) -> Result<(), FilesystemRefusal> {
    native::require_disk(dir, path)
}

/// Restrict an existing directory at `path` so only its owner can read, write, or enter it
/// (mode `0700` on macOS and GNU/Linux). Every unsupported target fails closed with the
/// `fs` refusal rather than silently leaving directory permissions unhardened.
pub fn set_owner_only_dir(path: &Path) -> io::Result<()> {
    native::set_owner_only_dir(path)
}

/// Restrict an existing directory at `path` so only its owner can read or traverse it, with no
/// write permission (mode `0500` on macOS and GNU/Linux), via an `O_DIRECTORY | O_NOFOLLOW`
/// descriptor owned by the effective user. Every unsupported target fails closed.
pub fn set_owner_read_only_dir(path: &Path) -> io::Result<()> {
    native::set_owner_read_only_dir(path)
}

/// Atomically create a new directory at `path` accessible only to its owner (mode `0700` on
/// macOS and GNU/Linux, with no `0755` window). Every unsupported target fails closed.
pub fn create_owner_only_dir(path: &Path) -> io::Result<()> {
    native::create_owner_only_dir(path)
}

/// Recursively create missing directory components of `path` with mode `0700`, refusing any
/// symlink or non-directory at the leaf or newly created branch (while tolerating existing live
/// system ancestor symlinks such as macOS `/var -> /private/var`). Every unsupported target fails
/// closed.
pub fn create_owner_only_dir_all(path: &Path) -> io::Result<()> {
    native::create_owner_only_dir_all(path)
}

/// Create or truncate a regular file at `path` with owner-only mode `0600` (`O_NOFOLLOW` +
/// `O_CLOEXEC`) and write `bytes`. Every unsupported target fails closed.
pub fn write_owner_only_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    native::write_owner_only_file(path, bytes)
}

/// Create a new regular file at `path` (`O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK`,
/// initial mode `0600`), write `bytes`, and tighten its descriptor to owner read-only mode `0400`
/// via `fchmod`. Never overwrites an existing entry or follows a symlink. Every unsupported target
/// fails closed.
pub fn write_owner_read_only_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    native::write_owner_read_only_file(path, bytes)
}

/// Atomically creates a new `0400` regular file `name` inside the verified [`OwnerOnlyDir`] `dir`
/// (`O_CREAT | O_EXCL | O_NOFOLLOW` temp file -> `write_all` -> `fchmod(0400)` -> `rename_noreplace_at`,
/// with automatic temp-file unlink on any error). Every unsupported target fails closed.
pub fn write_owner_read_only_file_at(
    dir: &OwnerOnlyDir,
    name: &std::ffi::OsStr,
    bytes: &[u8],
) -> io::Result<()> {
    dir.write_read_only_file(name, bytes)
}

/// Open an existing regular file read-only without following symlinks or blocking on FIFOs
/// (`O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`). Every unsupported target fails closed.
pub fn open_nofollow_ro(path: &Path) -> io::Result<File> {
    native::open_nofollow_ro(path)
}

/// Open a directory beneath a trusted root without following intermediate or leaf symlinks.
pub fn open_directory_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    native::open_directory_beneath(root, relative)
}

/// Open a regular file at `relative` beneath canonical directory `root` without following any
/// intermediate or leaf symbolic link (`openat` with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`) and
/// verify `S_ISREG` on the opened handle. Every unsupported target fails closed.
pub fn open_regular_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    native::open_regular_beneath(root, relative)
}

/// Atomically write `bytes` to a regular file at `relative` beneath canonical directory `root`
/// (mode `0600`) without following `root` or any intermediate or leaf symbolic link: inspects
/// existing entries via `fstatat(AT_SYMLINK_NOFOLLOW)`, stages into an exclusive `0600` sibling
/// temporary file with RAII cleanup on error, and publishes via `rename_noreplace_at` /
/// `renameat`. Every unsupported target fails closed.
pub fn write_regular_beneath(root: &Path, relative: &Path, bytes: &[u8]) -> io::Result<()> {
    native::write_regular_beneath(root, relative, bytes)
}

/// Remove a regular file at `relative` beneath canonical directory `root` without following `root`
/// or any intermediate or leaf symbolic link (`O_NOFOLLOW` walk + `fstatat(AT_SYMLINK_NOFOLLOW)` +
/// `unlinkat`). Returns `Ok(true)` if removed, `Ok(false)` if missing, and refuses symlinks,
/// directories, FIFOs, devices, and sockets without unlinking. Every unsupported target fails
/// closed.
pub fn remove_regular_beneath(root: &Path, relative: &Path) -> io::Result<bool> {
    native::remove_regular_beneath(root, relative)
}

/// Create a symbolic link at `link` pointing to `original`. Every unsupported target fails closed.
pub fn create_symlink(original: &Path, link: &Path) -> io::Result<()> {
    native::create_symlink(original, link)
}

/// Effective user ID of the calling process. Every unsupported target fails closed.
pub fn effective_uid() -> io::Result<u32> {
    native::effective_uid()
}

/// Verify via `lstat` that `path` is a real directory (never a symlink) owned by `expected_uid`
/// with owner-only permissions (no group/other/setuid/setgid/sticky bits).
pub fn verify_owner_only_dir(path: &Path, expected_uid: u32) -> io::Result<()> {
    native::verify_owner_only_dir(path, expected_uid)
}

/// Verify via `lstat` that `stop_at` and every ancestor directory down to and including `path`
/// is a real directory (never a symlink) owned by `expected_uid` with owner-only permissions.
pub fn verify_owner_only_ancestors(
    path: &Path,
    stop_at: &Path,
    expected_uid: u32,
) -> io::Result<()> {
    native::verify_owner_only_ancestors(path, stop_at, expected_uid)
}

/// Verify via `lstat` that `path` is a regular file (never a symlink) owned by `expected_uid`
/// with owner-only permissions (and owner-executable when `require_exec` is true), returning its
/// canonicalized path.
pub fn verify_owner_only_file(
    path: &Path,
    expected_uid: u32,
    require_exec: bool,
) -> io::Result<PathBuf> {
    native::verify_owner_only_file(path, expected_uid, require_exec)
}

/// What [`OwnerOnlyDir::ensure_symlink`] found at the name, or did there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymlinkOutcome {
    /// A symbolic link to the target was created (replacing a link to anything else).
    Created,
    /// A symbolic link to exactly the target was already there.
    AlreadyLinked,
    /// A real directory is there; it was left as it is.
    RealDirectory,
}

/// A directory held by descriptor: opened with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC |
/// O_NONBLOCK` and verified (`fstat`) to be a real directory owned by the expected account with
/// owner-only permissions. Its entries are then created, read and removed with `*at` calls on one plain
/// name relative to the descriptor, so a symbolic link swapped into the path afterwards can never
/// redirect a write outside it. Every unsupported target fails closed.
#[derive(Debug)]
pub struct OwnerOnlyDir {
    dir: File,
}

impl OwnerOnlyDir {
    /// Opens `path` (a symbolic link at its last component is refused) and verifies it.
    pub fn open(path: &Path, expected_uid: u32) -> io::Result<Self> {
        native::open_owner_only_dir(path, expected_uid).map(|dir| Self { dir })
    }

    /// Opens the existing child directory `name` (one plain component) without following a
    /// symbolic link and verifies it is an owner-only directory owned by `expected_uid`.
    pub fn open_child(&self, name: &std::ffi::OsStr, expected_uid: u32) -> io::Result<Self> {
        native::open_owner_only_child(&self.dir, name, expected_uid).map(|dir| Self { dir })
    }

    /// Opens the child directory `name` (one plain component), creating it with mode `0700`
    /// when missing, without following a symbolic link, and verifies it the same way. An
    /// existing child owned by `expected_uid` with a wider mode is tightened to `0700` through
    /// its descriptor; one owned by another account is refused.
    pub fn open_or_create_child(
        &self,
        name: &std::ffi::OsStr,
        expected_uid: u32,
    ) -> io::Result<Self> {
        native::open_or_create_owner_only_child(&self.dir, name, expected_uid)
            .map(|dir| Self { dir })
    }

    /// Atomically creates a new `0400` regular file `name` inside this directory: writes `bytes`
    /// to an exclusive `0600` temporary file inside `self`, tightens its inode to `0400` via
    /// `fchmod`, closes it, and publishes it via `rename_noreplace_at`. Never overwrites an
    /// existing file or symlink and always unlinks the temporary file on error.
    pub fn write_read_only_file(&self, name: &std::ffi::OsStr, bytes: &[u8]) -> io::Result<()> {
        native::write_owner_read_only_file_at(&self.dir, name, bytes)
    }

    /// Tightens this verified directory's inode to mode `0500` (owner read + search, no write)
    /// via `fchmod`.
    pub fn set_read_only(&self) -> io::Result<()> {
        native::set_owner_read_only_dir_handle(&self.dir)
    }

    /// Makes the entry `name` a symbolic link to `target`: a link to exactly `target` is kept, a
    /// link to anything else is replaced, a real directory is left as it is, and any other entry
    /// is refused ([`io::ErrorKind::AlreadyExists`]).
    pub fn ensure_symlink(
        &self,
        name: &std::ffi::OsStr,
        target: &Path,
    ) -> io::Result<SymlinkOutcome> {
        native::ensure_symlink_at(&self.dir, name, target)
    }

    /// Removes the entry `name` only when it is a symbolic link; `Ok(false)` when it is missing
    /// or anything else (which is left as it is).
    pub fn remove_symlink(&self, name: &std::ffi::OsStr) -> io::Result<bool> {
        native::remove_symlink_at(&self.dir, name)
    }

    /// Descriptor-pinned removal of a regular file `name` inside this directory via
    /// `fstatat(AT_SYMLINK_NOFOLLOW)` + `unlinkat`. Returns `Ok(true)` if removed, `Ok(false)` if
    /// missing, and refuses symlinks, directories, or other non-regular entries without unlinking.
    pub fn remove_regular_file(&self, name: &std::ffi::OsStr) -> io::Result<bool> {
        native::remove_regular_file_at(&self.dir, name)
    }
}

/// Whether the build target's default filesystem folds case when matching deny patterns
/// (true on macOS APFS/HFS+, false on GNU/Linux and unsupported targets).
pub fn paths_case_insensitive_by_default() -> bool {
    native::paths_case_insensitive_by_default()
}

/// Whether the build target exposes macOS `/var` -> `/private/var`, `/tmp` -> `/private/tmp`,
/// and `/etc` -> `/private/etc` root aliases.
pub fn has_macos_private_root_aliases() -> bool {
    native::has_macos_private_root_aliases()
}

/// Whether `path` resolves (following symbolic links) to an existing regular file with at least
/// one executable bit set (`mode & 0o111 != 0`) and neither setuid nor setgid (`mode & 0o6000 == 0`).
///
/// Fails closed (`false`) on missing paths, dangling/looping symlinks, directories, FIFOs,
/// devices, non-executable files, setuid/setgid binaries, or unsupported targets.
pub fn is_safe_executable_file(path: &Path) -> bool {
    native::is_safe_executable_file(path)
}

/// Resolves `path` to its canonical path if and only if [`is_safe_executable_file`] accepts it.
pub fn resolve_safe_executable_file(path: &Path) -> Option<PathBuf> {
    native::resolve_safe_executable_file(path)
}

/// Searches absolute directories in `dirs` for a single plain executable name `binary`, returning
/// the canonical path of the first candidate that passes [`is_safe_executable_file`].
///
/// Rejects empty, multi-segment, traversal (`.`, `..`), slash, backslash, or NUL-bearing `binary`
/// names and skips empty or non-absolute directories so the current working directory is never
/// probed.
pub fn find_safe_executable_in_dirs(
    dirs: impl IntoIterator<Item = PathBuf>,
    binary: &str,
) -> Option<PathBuf> {
    if !is_single_normal_binary_name(binary) {
        return None;
    }
    dirs.into_iter()
        .filter(|dir| !dir.as_os_str().is_empty() && dir.is_absolute())
        .find_map(|dir| resolve_safe_executable_file(&dir.join(binary)))
}

/// Searches absolute, non-symlink, root-owned, non-group/world-writable directories in `dirs` for
/// a single plain executable `name` (such as `pkexec`), accepting a regular file owned by `uid 0`
/// with an executable bit set and `(mode & 0o022) == 0`.
///
/// Permits setuid-root (`0o4000`) while still rejecting symlinks, setgid (`0o2000`), writable
/// binaries or parent directories, non-root ownership, traversal names, and unsupported targets.
pub fn find_safe_setuid_root_executable_in_dirs(dirs: &[&str], name: &str) -> Option<PathBuf> {
    if !is_single_normal_binary_name(name) {
        return None;
    }
    native::find_safe_setuid_root_executable_in_dirs(dirs, name)
}

fn is_single_normal_binary_name(binary: &str) -> bool {
    if binary.is_empty() || binary.contains('/') || binary.contains('\\') || binary.contains('\0') {
        return false;
    }
    let mut components = Path::new(binary).components();
    matches!(
        (components.next(), components.next()),
        (Some(std::path::Component::Normal(_)), None)
    )
}

/// Capacity and unprivileged free space of the filesystem holding a directory (`TASK-333.86`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilesystemUsage {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

impl FilesystemUsage {
    /// Bytes unavailable to unprivileged processes (`total - available`, saturating at zero).
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.available_bytes)
    }

    /// Percentage of capacity in use (`0..=100`), matching POSIX `df` ceiling rounding so `85.1%`
    /// reports `86` and crosses an `85%` alert threshold while `85.0%` reports `85`.
    pub fn used_percent(&self) -> u8 {
        if self.total_bytes == 0 {
            return 0;
        }
        let used = u128::from(self.used_bytes());
        if used == 0 {
            return 0;
        }
        let total = u128::from(self.total_bytes);
        used.saturating_mul(100).div_ceil(total).min(100) as u8
    }
}

/// Queries total and available bytes on the filesystem containing `path` via `statvfs(2)`.
pub fn filesystem_usage(path: &Path) -> io::Result<FilesystemUsage> {
    native::filesystem_usage(path)
}

/// Summary of regular-file bytes and newest modification timestamp inside a directory tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirTreeStats {
    pub total_bytes: u64,
    pub newest_mtime: SystemTime,
}

/// A verified directory descriptor opened with `O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC |
/// O_NONBLOCK` and owned by the expected account (`TASK-333.86`, rules §3.1). Every child lookup,
/// measurement, staging rename, and removal descends strictly through open descriptors so an
/// untrusted writer inside the tree can never redirect operations via symlinks or FIFOs.
pub struct SafeDirHandle {
    dir: File,
}

impl SafeDirHandle {
    /// Opens `path` without following a trailing symlink (stripping trailing `/` and refusing
    /// `.`/`..` traversal) and verifies ownership by `expected_uid`.
    pub fn open(path: &Path, expected_uid: u32) -> io::Result<Self> {
        native::open_safe_dir(path, expected_uid).map(|dir| Self { dir })
    }

    /// Opens direct child directory `name` relative to this descriptor without following symlinks.
    pub fn open_child(&self, name: &OsStr, expected_uid: u32) -> io::Result<Self> {
        native::open_safe_child_dir(&self.dir, name, expected_uid).map(|dir| Self { dir })
    }

    /// Creates a new `0700` private child directory `name` via `mkdirat` and opens it with
    /// `O_NOFOLLOW | O_DIRECTORY`, verifying owner-only mode and `expected_uid`.
    pub fn create_private_child(&self, name: &OsStr, expected_uid: u32) -> io::Result<Self> {
        native::create_private_child_dir(&self.dir, name, expected_uid).map(|dir| Self { dir })
    }

    /// Lists direct entry names (excluding `.` and `..`) inside this directory descriptor.
    pub fn list_entry_names(&self) -> io::Result<Vec<OsString>> {
        native::list_entry_names_at(&self.dir)
    }

    /// Recursively measures regular-file bytes and newest mtime beneath this descriptor without
    /// following symlinks, stopping early if `stop` becomes `true`.
    pub fn measure_tree(&self, stop: Option<&AtomicBool>) -> io::Result<DirTreeStats> {
        native::measure_tree_at(&self.dir, stop)
    }

    /// Moves every direct entry of `self` into `dest` via `renameat` (preserving `self`'s inode).
    pub fn stage_all_entries_into(&self, dest: &SafeDirHandle) -> io::Result<usize> {
        native::stage_all_entries_at(&self.dir, &dest.dir)
    }

    /// Discovers relative paths of real non-symlink subdirectories named `subdir_name` up to
    /// `max_depth` levels beneath `self` without following symlinks or `readdir`-scanning leaf
    /// sibling directories.
    pub fn find_named_subdir_paths(
        &self,
        subdir_name: &OsStr,
        max_depth: usize,
        stop: Option<&AtomicBool>,
    ) -> io::Result<Vec<Vec<OsString>>> {
        native::find_named_subdir_paths_at(&self.dir, subdir_name, max_depth, stop)
    }

    /// Moves each pre-discovered relative subdirectory path beneath `self` into `dest` via O(1)
    /// descriptor-anchored `openat` + `fstatat(AT_SYMLINK_NOFOLLOW)` + `renameat` (zero `readdir`).
    pub fn stage_relative_subdirs_into(
        &self,
        rel_paths: &[Vec<OsString>],
        dest: &SafeDirHandle,
    ) -> io::Result<usize> {
        native::stage_relative_subdirs_at(&self.dir, rel_paths, &dest.dir)
    }

    /// Recursively unlinks every entry beneath `self` (regular files, symlinks, FIFOs, sockets,
    /// subdirectories) without following symlinks, returning total freed regular-file bytes.
    pub fn remove_all_entries(&self, stop: Option<&AtomicBool>) -> io::Result<u64> {
        native::remove_all_entries_at(&self.dir, stop)
    }

    /// Removes an empty child directory `name` relative to `self` via `unlinkat(AT_REMOVEDIR)`.
    pub fn remove_empty_child_dir(&self, name: &OsStr) -> io::Result<()> {
        native::remove_empty_child_dir_at(&self.dir, name)
    }
}
