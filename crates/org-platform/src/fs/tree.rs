//! Descriptor-anchored, symlink-immune directory tree operations (`TASK-333.86`, rules §3.1).
//!
//! Every traversal, measurement, staging rename, and recursive removal descends strictly through
//! already-open directory descriptors using `openat(O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC
//! | O_NONBLOCK)`, `fstatat(AT_SYMLINK_NOFOLLOW)`, `renameat`, and `unlinkat`, so an attacker who
//! can write inside the target tree can never redirect operations outside via symlink swaps or
//! stall the office on a FIFO.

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

pub(super) fn measure_tree_at(dir: &File, stop: Option<&AtomicBool>) -> io::Result<DirTreeStats> {
    let mut newest_mtime = dir
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut total_bytes = 0u64;
    let mut stack = vec![clone_dir_fd(dir)?];
    while let Some(cur) = stack.pop() {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        let Ok(names) = list_c_names(&cur) else {
            continue;
        };
        for cname in names {
            if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                return Ok(DirTreeStats {
                    total_bytes,
                    newest_mtime,
                });
            }
            let Ok(stat) = lstat_at(&cur, &cname) else {
                continue;
            };
            let kind = stat.st_mode & libc::S_IFMT;
            if kind == libc::S_IFLNK {
                continue;
            }
            let mtime = stat_mtime(&stat);
            if mtime > newest_mtime {
                newest_mtime = mtime;
            }
            if kind == libc::S_IFDIR {
                if let Ok(child) = open_dir_fd_at(&cur, &cname) {
                    stack.push(child);
                }
            } else if kind == libc::S_IFREG {
                if let Ok(size) = u64::try_from(stat.st_size) {
                    total_bytes = total_bytes.saturating_add(size);
                }
            }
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

pub(super) fn stage_named_subdirs_at(
    src: &File,
    subdir_name: &OsStr,
    max_depth: usize,
    dest: &File,
) -> io::Result<usize> {
    let target = entry_name(subdir_name)?;
    let mut moved = 0usize;
    let mut seq = 0u64;
    let mut stack = vec![(clone_dir_fd(src)?, 0usize)];
    while let Some((cur, depth)) = stack.pop() {
        let Ok(names) = list_c_names(&cur) else {
            continue;
        };
        for cname in names {
            let Ok(stat) = lstat_at(&cur, &cname) else {
                continue;
            };
            if (stat.st_mode & libc::S_IFMT) != libc::S_IFDIR {
                continue;
            }
            if cname.as_c_str() == target.as_c_str() {
                seq += 1;
                let dest_name = CString::new(format!("staged-{seq}")).expect("static ASCII name");
                // SAFETY: `cur` and `dest` are open directory descriptors; names are NUL-terminated.
                let rc = unsafe {
                    libc::renameat(
                        cur.as_raw_fd(),
                        cname.as_ptr(),
                        dest.as_raw_fd(),
                        dest_name.as_ptr(),
                    )
                };
                if rc == 0 {
                    moved += 1;
                }
            } else if depth < max_depth {
                if let Ok(child) = open_dir_fd_at(&cur, &cname) {
                    stack.push((child, depth + 1));
                }
            }
        }
    }
    Ok(moved)
}

pub(super) fn remove_all_entries_at(dir: &File, stop: Option<&AtomicBool>) -> io::Result<u64> {
    let mut freed = 0u64;
    // Post-order iterative stack: `(dir_fd, pending_child_dir_to_rmdir_in_parent)`.
    let mut stack: Vec<(File, Option<(usize, CString)>)> = vec![(clone_dir_fd(dir)?, None)];
    let mut visited: Vec<bool> = vec![false];
    while let Some(idx) = stack.len().checked_sub(1) {
        if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        if !visited[idx] {
            visited[idx] = true;
            let names = list_c_names(&stack[idx].0).unwrap_or_default();
            let mut subdirs = Vec::new();
            for cname in names {
                if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                    return Ok(freed);
                }
                let Ok(stat) = lstat_at(&stack[idx].0, &cname) else {
                    continue;
                };
                let kind = stat.st_mode & libc::S_IFMT;
                if kind == libc::S_IFDIR {
                    if let Ok(child) = open_dir_fd_at(&stack[idx].0, &cname) {
                        subdirs.push((child, cname));
                    }
                } else {
                    // Unlink regular files, symlinks, FIFOs, sockets, and other non-directories
                    // without ever following symlinks.
                    // SAFETY: `stack[idx].0` is an open directory fd; `cname` is NUL-terminated.
                    let rc = unsafe { libc::unlinkat(stack[idx].0.as_raw_fd(), cname.as_ptr(), 0) };
                    if rc == 0 && kind == libc::S_IFREG {
                        if let Ok(size) = u64::try_from(stat.st_size) {
                            freed = freed.saturating_add(size);
                        }
                    }
                }
            }
            for (child, cname) in subdirs {
                stack.push((child, Some((idx, cname))));
                visited.push(false);
            }
        } else {
            let (_, parent_link) = stack.pop().expect("non-empty stack");
            visited.pop();
            if let Some((parent_idx, cname)) = parent_link {
                // SAFETY: `stack[parent_idx].0` is an open directory fd; `AT_REMOVEDIR` removes
                // only an empty directory without following symlinks.
                unsafe {
                    libc::unlinkat(
                        stack[parent_idx].0.as_raw_fd(),
                        cname.as_ptr(),
                        libc::AT_REMOVEDIR,
                    );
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
