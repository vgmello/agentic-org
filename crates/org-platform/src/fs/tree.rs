//! Descriptor-anchored, symlink-immune directory tree operations (`TASK-333.86`, rules §3.1).
//!
//! Every traversal, measurement, staging rename, and recursive removal descends strictly through
//! already-open directory descriptors using `openat(O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC
//! | O_NONBLOCK)`, `fstatat(AT_SYMLINK_NOFOLLOW)`, `renameat`, and `unlinkat`, maintaining strictly
//! `O(depth)` simultaneous open file descriptors (capped at [`MAX_TREE_DEPTH`]) so wide Cargo
//! `.fingerprint/` directories never exhaust `RLIMIT_NOFILE` (`EMFILE`).

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use super::shared::{entry_name, normalize_lstat_path, verify_owner_only_dir_handle};
use super::DirTreeStats;

const DIR_OPEN_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;

/// Hard depth cap for descriptor-anchored tree walks so simultaneous open FDs stay strictly
/// bounded well below macOS (`256`) and Linux (`1024`) `RLIMIT_NOFILE` defaults.
const MAX_TREE_DEPTH: usize = 128;

struct DirStream(*mut libc::DIR);

impl Drop for DirStream {
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by `fdopendir` and has not been closed yet.
        unsafe {
            libc::closedir(self.0);
        }
    }
}

fn open_dir_fd_at(parent: &File, cname: &CStr) -> io::Result<File> {
    // SAFETY: `parent` is a live directory descriptor and `cname` is NUL-terminated.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), cname.as_ptr(), DIR_OPEN_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just opened by `openat` and is uniquely owned here.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn verify_owned_dir(dir: &File, expected_uid: u32) -> io::Result<()> {
    let meta = dir.metadata()?;
    if !meta.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the opened entry is not a directory",
        ));
    }
    if meta.uid() != expected_uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the directory is not owned by the expected account",
        ));
    }
    Ok(())
}

pub(super) fn open_safe_dir(path: &Path, expected_uid: u32) -> io::Result<File> {
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "directory path must not contain traversal components",
        ));
    }
    let norm = normalize_lstat_path(path);
    let cpath = CString::new(norm.as_os_str().as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "directory path contains an interior NUL byte",
        )
    })?;
    // SAFETY: `cpath` is NUL-terminated; `DIR_OPEN_FLAGS` refuses symlinks and non-directories.
    let fd = unsafe { libc::open(cpath.as_ptr(), DIR_OPEN_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just opened by `open` and is uniquely owned here.
    let file = unsafe { File::from_raw_fd(fd) };
    verify_owned_dir(&file, expected_uid)?;
    Ok(file)
}

pub(super) fn open_safe_child_dir(
    parent: &File,
    name: &OsStr,
    expected_uid: u32,
) -> io::Result<File> {
    let cname = entry_name(name)?;
    let child = open_dir_fd_at(parent, &cname)?;
    verify_owned_dir(&child, expected_uid)?;
    Ok(child)
}

pub(super) fn create_private_child_dir(
    parent: &File,
    name: &OsStr,
    expected_uid: u32,
) -> io::Result<File> {
    let cname = entry_name(name)?;
    // SAFETY: `parent` is a live directory descriptor and `cname` is NUL-terminated.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), cname.as_ptr(), 0o700) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let child = open_dir_fd_at(parent, &cname)?;
    verify_owner_only_dir_handle(&child, expected_uid)?;
    Ok(child)
}

fn list_c_names(dir: &File) -> io::Result<Vec<CString>> {
    // SAFETY: `dir` is a live directory descriptor; `F_DUPFD_CLOEXEC` duplicates it with CLOEXEC.
    let dup_fd = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `dup_fd` is owned exclusively and transferred to `fdopendir` on success.
    let dirp = unsafe { libc::fdopendir(dup_fd) };
    if dirp.is_null() {
        let err = io::Error::last_os_error();
        // SAFETY: `fdopendir` failed, so `dup_fd` is still owned by us and must be closed.
        unsafe {
            libc::close(dup_fd);
        }
        return Err(err);
    }
    let stream = DirStream(dirp);
    // SAFETY: `stream.0` is an open `DIR*`; rewind ensures iteration starts from entry 0.
    unsafe {
        libc::rewinddir(stream.0);
    }
    let mut names = Vec::new();
    loop {
        super::set_errno(0)?;
        // SAFETY: `stream.0` is a valid open `DIR*`; returned pointer is valid until next call.
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            let err = io::Error::last_os_error();
            if err.raw_os_error().unwrap_or(0) != 0 {
                return Err(err);
            }
            break;
        }
        // SAFETY: `d_name` is a NUL-terminated C string inside the `dirent` struct.
        let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()).to_bytes() };
        if bytes == b"." || bytes == b".." || bytes.is_empty() {
            continue;
        }
        if let Ok(cname) = CString::new(bytes) {
            names.push(cname);
        }
    }
    Ok(names)
}

fn lstat_at(dir: &File, cname: &CStr) -> io::Result<libc::stat> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `dir` is live, `cname` is NUL-terminated, `stat` is writable, and
    // `AT_SYMLINK_NOFOLLOW` prevents following symbolic links.
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            cname.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fstatat` succeeded and initialized `stat`.
    Ok(unsafe { stat.assume_init() })
}

fn stat_mtime(stat: &libc::stat) -> SystemTime {
    if stat.st_mtime < 0 {
        return SystemTime::UNIX_EPOCH;
    }
    let secs = stat.st_mtime as u64;
    let nanos = u32::try_from(stat.st_mtime_nsec)
        .ok()
        .filter(|n| *n < 1_000_000_000)
        .unwrap_or(0);
    SystemTime::UNIX_EPOCH + Duration::new(secs, nanos)
}

fn clone_dir_fd(dir: &File) -> io::Result<File> {
    // SAFETY: `dir` is a live directory descriptor; `F_DUPFD_CLOEXEC` duplicates it with CLOEXEC.
    let dup_fd = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `dup_fd` is newly created and uniquely owned here.
    Ok(unsafe { File::from_raw_fd(dup_fd) })
}

pub(super) fn list_entry_names_at(dir: &File) -> io::Result<Vec<OsString>> {
    Ok(list_c_names(dir)?
        .into_iter()
        .map(|c| OsString::from_vec(c.into_bytes()))
        .collect())
}

struct MeasureFrame {
    dir: File,
    pending_subdirs: Vec<CString>,
}

fn scan_measure_dir(
    dir: &File,
    total_bytes: &mut u64,
    newest_mtime: &mut SystemTime,
    stop: Option<&AtomicBool>,
) -> Vec<CString> {
    let mut subdirs = Vec::new();
    let Ok(names) = list_c_names(dir) else {
        return subdirs;
    };
    for cname in names {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        let Ok(stat) = lstat_at(dir, &cname) else {
            continue;
        };
        let kind = stat.st_mode & libc::S_IFMT;
        if kind == libc::S_IFLNK {
            continue;
        }
        let mtime = stat_mtime(&stat);
        if mtime > *newest_mtime {
            *newest_mtime = mtime;
        }
        if kind == libc::S_IFDIR {
            subdirs.push(cname);
        } else if kind == libc::S_IFREG {
            if let Ok(size) = u64::try_from(stat.st_size) {
                *total_bytes = total_bytes.saturating_add(size);
            }
        }
    }
    subdirs
}

/// Strictly `O(depth)` open-FD iterative measurement (one open `File` per ancestor level, capped
/// at [`MAX_TREE_DEPTH`]), never following symlinks.
pub(super) fn measure_tree_at(dir: &File, stop: Option<&AtomicBool>) -> io::Result<DirTreeStats> {
    let mut newest_mtime = dir
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut total_bytes = 0u64;
    let root_fd = clone_dir_fd(dir)?;
    let root_subdirs = scan_measure_dir(&root_fd, &mut total_bytes, &mut newest_mtime, stop);
    let mut stack = vec![MeasureFrame {
        dir: root_fd,
        pending_subdirs: root_subdirs,
    }];
    while !stack.is_empty() {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        let depth = stack.len();
        let top = stack.last_mut().expect("non-empty stack");
        let Some(child_name) = top.pending_subdirs.pop() else {
            stack.pop();
            continue;
        };
        if depth >= MAX_TREE_DEPTH {
            continue;
        }
        if let Ok(child_fd) = open_dir_fd_at(&top.dir, &child_name) {
            let subdirs = scan_measure_dir(&child_fd, &mut total_bytes, &mut newest_mtime, stop);
            stack.push(MeasureFrame {
                dir: child_fd,
                pending_subdirs: subdirs,
            });
        }
    }
    Ok(DirTreeStats {
        total_bytes,
        newest_mtime,
    })
}

pub(super) fn stage_all_entries_at(src: &File, dest: &File) -> io::Result<usize> {
    let names = list_c_names(src)?;
    let mut moved = 0usize;
    for cname in names {
        // SAFETY: `src` and `dest` are open directory descriptors; `cname` is NUL-terminated.
        let rc = unsafe {
            libc::renameat(
                src.as_raw_fd(),
                cname.as_ptr(),
                dest.as_raw_fd(),
                cname.as_ptr(),
            )
        };
        if rc == 0 {
            moved += 1;
        }
    }
    Ok(moved)
}

/// Discovers relative paths (each component a single verified entry name) of real non-symlink
/// subdirectories named `subdir_name` up to `max_depth` levels beneath `dir`, using strictly
/// `O(depth)` open FDs and probing `fstatat(dir, subdir_name)` at `depth == max_depth` so leaf
/// directories like `debug/deps/` or `.fingerprint/` are never `readdir`-scanned.
pub(super) fn find_named_subdir_paths_at(
    dir: &File,
    subdir_name: &OsStr,
    max_depth: usize,
    stop: Option<&AtomicBool>,
) -> io::Result<Vec<Vec<OsString>>> {
    let target = entry_name(subdir_name)?;
    let target_os = subdir_name.to_os_string();
    let effective_max = max_depth.min(MAX_TREE_DEPTH);
    let mut found = Vec::new();
    let mut stack: Vec<(File, Vec<OsString>, Vec<CString>)> =
        vec![(clone_dir_fd(dir)?, Vec::new(), list_dir_child_names(dir))];
    while let Some(top) = stack.last_mut() {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        let depth = top.1.len();
        let Some(cname) = top.2.pop() else {
            stack.pop();
            continue;
        };
        let Ok(stat) = lstat_at(&top.0, &cname) else {
            continue;
        };
        if (stat.st_mode & libc::S_IFMT) != libc::S_IFDIR {
            continue;
        }
        let mut child_path = top.1.clone();
        child_path.push(OsString::from_vec(cname.as_bytes().to_vec()));
        if cname.as_c_str() == target.as_c_str() {
            found.push(child_path);
            continue;
        }
        let next_depth = depth + 1;
        if next_depth > effective_max {
            continue;
        }
        let Ok(child_fd) = open_dir_fd_at(&top.0, &cname) else {
            continue;
        };
        if next_depth == effective_max {
            // At the deepest allowed parent level, check only `fstatat(child, target)` — zero
            // `readdir` on huge sibling directories like `debug/deps/` or `.fingerprint/`.
            if lstat_at(&child_fd, &target)
                .is_ok_and(|s| (s.st_mode & libc::S_IFMT) == libc::S_IFDIR)
            {
                child_path.push(target_os.clone());
                found.push(child_path);
            }
        } else {
            let subdirs = list_dir_child_names(&child_fd);
            stack.push((child_fd, child_path, subdirs));
        }
    }
    Ok(found)
}

fn list_dir_child_names(dir: &File) -> Vec<CString> {
    list_c_names(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|cname| {
            lstat_at(dir, cname).is_ok_and(|s| (s.st_mode & libc::S_IFMT) == libc::S_IFDIR)
        })
        .collect()
}

/// Stages each pre-discovered relative subdirectory path (e.g. `["debug", "incremental"]`) from
/// `src` into `dest` via O(1) descriptor-anchored `openat(O_NOFOLLOW | O_DIRECTORY)` +
/// `fstatat(AT_SYMLINK_NOFOLLOW)` + `renameat` — performing zero `readdir` calls so it is safe to
/// invoke under a brief session-registry lock.
pub(super) fn stage_relative_subdirs_at(
    src: &File,
    rel_paths: &[Vec<OsString>],
    dest: &File,
) -> io::Result<usize> {
    let mut moved = 0usize;
    let mut seq = 0u64;
    for rel in rel_paths {
        let Some((leaf, parents)) = rel.split_last() else {
            continue;
        };
        let Ok(leaf_c) = entry_name(leaf) else {
            continue;
        };
        let mut cur = clone_dir_fd(src)?;
        let mut ok = true;
        for parent in parents {
            let Ok(parent_c) = entry_name(parent) else {
                ok = false;
                break;
            };
            match open_dir_fd_at(&cur, &parent_c) {
                Ok(next) => cur = next,
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        if !lstat_at(&cur, &leaf_c).is_ok_and(|s| (s.st_mode & libc::S_IFMT) == libc::S_IFDIR) {
            continue;
        }
        seq += 1;
        let dest_name = CString::new(format!("staged-{seq}")).expect("static ASCII name");
        // SAFETY: `cur` and `dest` are open directory descriptors; both names are NUL-terminated.
        let rc = unsafe {
            libc::renameat(
                cur.as_raw_fd(),
                leaf_c.as_ptr(),
                dest.as_raw_fd(),
                dest_name.as_ptr(),
            )
        };
        if rc == 0 {
            moved += 1;
        }
    }
    Ok(moved)
}

struct RemoveFrame {
    dir: File,
    name_in_parent: Option<CString>,
    pending_subdirs: Vec<CString>,
}

fn unlink_non_dirs_and_collect_subdirs(
    dir: &File,
    freed: &mut u64,
    stop: Option<&AtomicBool>,
) -> Vec<CString> {
    let mut subdirs = Vec::new();
    for cname in list_c_names(dir).unwrap_or_default() {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        let Ok(stat) = lstat_at(dir, &cname) else {
            continue;
        };
        let kind = stat.st_mode & libc::S_IFMT;
        if kind == libc::S_IFDIR {
            subdirs.push(cname);
        } else {
            // Unlink regular files, symlinks, FIFOs, sockets, and other non-directories without
            // ever following symlinks.
            // SAFETY: `dir` is an open directory descriptor; `cname` is NUL-terminated.
            let rc = unsafe { libc::unlinkat(dir.as_raw_fd(), cname.as_ptr(), 0) };
            if rc == 0 && kind == libc::S_IFREG {
                if let Ok(size) = u64::try_from(stat.st_size) {
                    *freed = freed.saturating_add(size);
                }
            }
        }
    }
    subdirs
}

/// Strictly `O(depth)` open-FD post-order removal (one open `File` per ancestor level, capped at
/// [`MAX_TREE_DEPTH`]), never following symlinks and unlinking non-directory special files.
pub(super) fn remove_all_entries_at(dir: &File, stop: Option<&AtomicBool>) -> io::Result<u64> {
    let mut freed = 0u64;
    let root_fd = clone_dir_fd(dir)?;
    let root_subdirs = unlink_non_dirs_and_collect_subdirs(&root_fd, &mut freed, stop);
    let mut stack = vec![RemoveFrame {
        dir: root_fd,
        name_in_parent: None,
        pending_subdirs: root_subdirs,
    }];
    while !stack.is_empty() {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        let depth = stack.len();
        let next_child = stack.last_mut().and_then(|top| top.pending_subdirs.pop());
        if let Some(child_name) = next_child {
            if depth >= MAX_TREE_DEPTH {
                continue;
            }
            let parent_dir = &stack.last().expect("non-empty stack").dir;
            if let Ok(child_fd) = open_dir_fd_at(parent_dir, &child_name) {
                let subdirs = unlink_non_dirs_and_collect_subdirs(&child_fd, &mut freed, stop);
                stack.push(RemoveFrame {
                    dir: child_fd,
                    name_in_parent: Some(child_name),
                    pending_subdirs: subdirs,
                });
            }
        } else {
            let finished = stack.pop().expect("non-empty stack");
            drop(finished.dir);
            if let (Some(name), Some(parent)) = (finished.name_in_parent, stack.last()) {
                // SAFETY: `parent.dir` is an open directory descriptor; `AT_REMOVEDIR` removes
                // only an empty directory without following symlinks.
                unsafe {
                    libc::unlinkat(parent.dir.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR);
                }
            }
        }
    }
    Ok(freed)
}

pub(super) fn remove_empty_child_dir_at(dir: &File, name: &OsStr) -> io::Result<()> {
    let cname = entry_name(name)?;
    // SAFETY: `dir` is an open directory fd; `AT_REMOVEDIR` removes only an empty directory.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), cname.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
