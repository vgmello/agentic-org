//! Fixed office Git `PATH` directories and fail-closed writability verification (`TASK-349`).
//!
//! Keeps all OS differences behind `org-platform` (ADR-0017 LNX-5) so `org-git`,
//! `org-session-presets`, and `org-office-sessions` share one authoritative directory list and
//! one safety validator.

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};

/// Office fixed system `PATH` directories searched for `git` and its helpers on macOS.
pub const MACOS_FIXED_GIT_PATH_DIRS: &[&str] =
    &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];

/// Office fixed system `PATH` directories searched for `git` and its helpers on GNU/Linux.
pub const LINUX_FIXED_GIT_PATH_DIRS: &[&str] = &["/usr/local/bin", "/usr/bin", "/bin"];

/// Office fixed system `PATH` directories for the current target OS.
/// Unsupported targets return an empty slice (fail closed).
pub fn fixed_git_path_dirs() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    return MACOS_FIXED_GIT_PATH_DIRS;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    return LINUX_FIXED_GIT_PATH_DIRS;
    #[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
    return &[];
}

/// Ownership and writability policy applied to a fixed office Git `PATH` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedGitPathPolicy {
    /// Strict system-owned directory (all Linux fixed git dirs, macOS `/usr/bin` & `/bin`):
    /// must not be group/world-writable (`mode & 0o022 == 0`), and when running unprivileged
    /// (`euid != 0`), must neither be owned by nor writable by the current user.
    StrictSystem,
    /// macOS Homebrew prefix (`/opt/homebrew/bin`, `/usr/local/bin`, `/opt/homebrew/Cellar/...`):
    /// owned by `root` or the current user, never world-writable (`mode & 0o002 == 0`), and
    /// group-writable (`0o020`) only for the macOS `admin` group (`gid == 80`, standard Homebrew
    /// install layout). Agent writes are blocked by the OS sandbox write-deny profile.
    MacOsHomebrewPrefix,
}

/// Selects the macOS fixed Git `PATH` policy for `dir`: `MacOsHomebrewPrefix` strictly for
/// paths inside `/opt/homebrew` or `/usr/local`, and `StrictSystem` for everything else
/// (including `/`, `/opt`, `/usr`, `/usr/bin`, `/bin`, and any user workspace/home path).
#[cfg_attr(
    not(any(target_os = "macos", test)),
    allow(
        dead_code,
        reason = "used by the macOS policy selector and cross-platform unit tests"
    )
)]
fn macos_fixed_git_path_policy_for_dir(dir: &Path) -> FixedGitPathPolicy {
    let norm = normalize_no_trailing_slash(dir);
    if norm == Path::new("/opt/homebrew")
        || norm.starts_with("/opt/homebrew")
        || norm == Path::new("/usr/local")
        || norm.starts_with("/usr/local")
    {
        FixedGitPathPolicy::MacOsHomebrewPrefix
    } else {
        FixedGitPathPolicy::StrictSystem
    }
}

/// Selects the fixed Git `PATH` policy for `dir` on the current target OS.
pub fn fixed_git_path_policy_for_dir(dir: &Path) -> FixedGitPathPolicy {
    #[cfg(target_os = "macos")]
    {
        macos_fixed_git_path_policy_for_dir(dir)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = dir;
        FixedGitPathPolicy::StrictSystem
    }
}

/// Returns `true` when `candidate` overlaps any directory in `fixed_dirs` symmetrically
/// (`candidate` is equal to, inside, or an ancestor of a fixed dir), checking both lexical and
/// canonicalized forms so symlink aliases (such as Linux `/bin -> /usr/bin`) or mounting `/` /
/// `/usr` / `/opt/homebrew` cannot bypass fixed-PATH write protection.
pub fn path_overlaps_fixed_git_dirs(candidate: &Path, fixed_dirs: &[&str]) -> bool {
    let norm_candidate = normalize_no_trailing_slash(candidate);
    if !norm_candidate.is_absolute() {
        return false;
    }
    let canon_candidate = std::fs::canonicalize(&norm_candidate).ok();
    let case_insensitive = crate::fs::paths_case_insensitive_by_default();
    for raw in fixed_dirs {
        let fixed = normalize_no_trailing_slash(Path::new(raw));
        if !fixed.is_absolute() {
            continue;
        }
        if paths_overlap_sym(&norm_candidate, &fixed, case_insensitive) {
            return true;
        }
        if let Some(ref c_cand) = canon_candidate {
            if paths_overlap_sym(c_cand, &fixed, case_insensitive) {
                return true;
            }
        }
        if let Ok(canon_fixed) = std::fs::canonicalize(&fixed) {
            if paths_overlap_sym(&norm_candidate, &canon_fixed, case_insensitive) {
                return true;
            }
            if let Some(ref c_cand) = canon_candidate {
                if paths_overlap_sym(c_cand, &canon_fixed, case_insensitive) {
                    return true;
                }
            }
        }
    }
    false
}

fn paths_overlap_sym(a: &Path, b: &Path, case_insensitive: bool) -> bool {
    if case_insensitive {
        let a_low = PathBuf::from(a.to_string_lossy().to_ascii_lowercase());
        let b_low = PathBuf::from(b.to_string_lossy().to_ascii_lowercase());
        a_low.starts_with(&b_low) || b_low.starts_with(&a_low)
    } else {
        a.starts_with(b) || b.starts_with(a)
    }
}

/// Validates a single directory entry in the office fixed Git `PATH`.
///
/// Re-evaluates `policy_for` for every ancestor of both `dir` and its resolved canonical target so
/// a symlink inside a Homebrew prefix cannot escape to a user-owned workspace directory.
///
/// - Returns `Ok(None)` if `dir` does not exist (`NotFound`), so absent optional directories
///   (e.g. `/opt/homebrew/bin` on an Intel Mac without Homebrew) are omitted from `PATH`.
/// - Returns `Ok(Some(canonical_dir))` if `dir` exists as a directory (or symlink to a directory,
///   such as Linux `/bin -> /usr/bin`) and every ancestor of both `dir` and `canonical_dir` passes
///   its per-path `policy_for`.
/// - Fails closed with `Err(PermissionDenied | InvalidInput | ...)` on relative/traversal paths,
///   non-directories, dangling/looping symlinks, or any group/world-writable or untrusted-owner
///   directory along the chain.
pub fn validate_fixed_git_path_dir(
    dir: &Path,
    policy_for: impl Fn(&Path) -> FixedGitPathPolicy,
) -> io::Result<Option<PathBuf>> {
    validate_fixed_git_path_dir_ref(dir, &policy_for)
}

fn validate_fixed_git_path_dir_ref(
    dir: &Path,
    policy_for: &dyn Fn(&Path) -> FixedGitPathPolicy,
) -> io::Result<Option<PathBuf>> {
    let norm = require_clean_abs_path(dir)?;
    let meta = match std::fs::symlink_metadata(&norm) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let ft = meta.file_type();
    if !ft.is_dir() && !ft.is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("fixed git PATH entry {} is not a directory", norm.display()),
        ));
    }
    // Verify the symlink's parent chain before following it (a symlink inode itself has 0777 mode
    // on Linux, so check its ancestors rather than the symlink inode's mode).
    let raw_start = if ft.is_symlink() {
        norm.parent()
    } else {
        Some(norm.as_path())
    };
    if let Some(start) = raw_start {
        check_ancestor_chain(start, policy_for)?;
    }
    let canon = std::fs::canonicalize(&norm).map_err(|err| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "fixed git PATH entry {} could not be resolved safely: {err}",
                norm.display()
            ),
        )
    })?;
    let canon_meta = std::fs::symlink_metadata(&canon)?;
    if !canon_meta.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "fixed git PATH entry {} resolves to non-directory {}",
                norm.display(),
                canon.display()
            ),
        ));
    }
    check_ancestor_chain(&canon, policy_for)?;
    Ok(Some(canon))
}

/// Validates a `git` executable candidate inside a fixed office Git `PATH` directory.
///
/// Re-evaluates `policy_for` on the resolved canonical binary's parent directory so a symlink
/// inside a Homebrew prefix pointing outside `/opt/homebrew` or `/usr/local` hits `StrictSystem`.
///
/// - Returns `Ok(None)` when `candidate` does not exist (`NotFound`).
/// - Returns `Ok(Some(canonical_exe))` when `candidate` resolves to a regular, executable,
///   non-setuid/non-setgid file that is not writable under `policy_for(parent)` and whose
///   canonical parent directory also passes [`validate_fixed_git_path_dir`].
/// - Fails closed with `Err(PermissionDenied)` on any unsafe, writable, setuid/setgid, or
///   symlink-escaped executable.
pub fn validate_fixed_git_executable(
    candidate: &Path,
    policy_for: impl Fn(&Path) -> FixedGitPathPolicy,
) -> io::Result<Option<PathBuf>> {
    let norm = require_clean_abs_path(candidate)?;
    match std::fs::symlink_metadata(&norm) {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    }
    let canon = crate::fs::resolve_safe_executable_file(&norm).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "git candidate {} is not a safe non-setuid executable file",
                norm.display()
            ),
        )
    })?;
    let parent = canon.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "resolved git binary has no parent directory",
        )
    })?;
    let canon_policy = policy_for(parent);
    let meta = std::fs::symlink_metadata(&canon)?;
    let euid = crate::fs::effective_uid()?;
    let writable_by_proc = is_writable_by_current_process(&canon)?;
    if !is_safe_fixed_git_entry_meta(
        meta.file_type().is_file(),
        meta.uid(),
        meta.gid(),
        euid,
        meta.permissions().mode(),
        writable_by_proc,
        canon_policy,
    ) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "git binary {} failed fixed-PATH ownership/writability check (uid={}, gid={}, mode={:04o})",
                canon.display(),
                meta.uid(),
                meta.gid(),
                meta.permissions().mode() & 0o7777
            ),
        ));
    }
    if validate_fixed_git_path_dir_ref(parent, &policy_for)?.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("resolved git binary parent {} is missing", parent.display()),
        ));
    }
    if let Some(raw_parent) = norm.parent() {
        if raw_parent != parent
            && validate_fixed_git_path_dir_ref(raw_parent, &policy_for)?.is_none()
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("git candidate parent {} is missing", raw_parent.display()),
            ));
        }
    }
    Ok(Some(canon))
}

fn require_clean_abs_path(path: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty()
        || !path.is_absolute()
        || path.as_os_str().as_bytes().contains(&0)
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid fixed git PATH entry: {}", path.display()),
        ));
    }
    Ok(normalize_no_trailing_slash(path))
}

fn normalize_no_trailing_slash(path: &Path) -> PathBuf {
    path.components().collect()
}

fn check_ancestor_chain(
    dir: &Path,
    policy_for: &dyn Fn(&Path) -> FixedGitPathPolicy,
) -> io::Result<()> {
    let euid = crate::fs::effective_uid()?;
    for ancestor in dir.ancestors() {
        let meta = std::fs::symlink_metadata(ancestor)?;
        let writable_by_proc = is_writable_by_current_process(ancestor)?;
        let policy = policy_for(ancestor);
        if !is_safe_fixed_git_entry_meta(
            meta.file_type().is_dir(),
            meta.uid(),
            meta.gid(),
            euid,
            meta.permissions().mode(),
            writable_by_proc,
            policy,
        ) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "fixed git PATH directory {} (via {}) is writable or untrusted (uid={}, gid={}, mode={:04o})",
                    ancestor.display(),
                    dir.display(),
                    meta.uid(),
                    meta.gid(),
                    meta.permissions().mode() & 0o7777
                ),
            ));
        }
    }
    Ok(())
}

/// Linux user-namespace overflow UID (mapped from host `root` inside unprivileged containers).
const OVERFLOW_UID: u32 = 65_534;
/// Standard macOS `admin` group GID (`chgrp admin` on `/opt/homebrew` & `/usr/local`).
const MACOS_ADMIN_GID: u32 = 80;

/// Pure metadata decision shared by directory and binary checks (unit-tested for both macOS and
/// Linux policies on every OS).
pub(crate) fn is_safe_fixed_git_entry_meta(
    expected_kind: bool,
    uid: u32,
    gid: u32,
    euid: u32,
    mode: u32,
    writable_by_process: bool,
    policy: FixedGitPathPolicy,
) -> bool {
    if !expected_kind || (mode & 0o002) != 0 {
        return false;
    }
    match policy {
        FixedGitPathPolicy::StrictSystem => {
            if (mode & 0o020) != 0 {
                return false;
            }
            if euid == 0 {
                uid == 0
            } else {
                (uid == 0 || uid == OVERFLOW_UID) && uid != euid && !writable_by_process
            }
        }
        FixedGitPathPolicy::MacOsHomebrewPrefix => {
            let group_writable = (mode & 0o020) != 0;
            if group_writable && gid != MACOS_ADMIN_GID {
                return false;
            }
            if uid == 0 {
                euid == 0 || !writable_by_process || group_writable
            } else {
                uid == euid
            }
        }
    }
}

fn is_writable_by_current_process(path: &Path) -> io::Result<bool> {
    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains an interior NUL byte",
        )
    })?;
    // SAFETY: `c_path` is a live NUL-terminated pathname; `access(2)` only inspects permissions.
    Ok(unsafe { libc::access(c_path.as_ptr(), libc::W_OK) } == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_policy_rejects_group_world_writable_and_linux_user_writable() {
        // StrictSystem (Linux / macOS system dirs): rejects 0o022 (even gid=80), user-owned, and W_OK.
        assert!(is_safe_fixed_git_entry_meta(
            true,
            0,
            0,
            1001,
            0o755,
            false,
            FixedGitPathPolicy::StrictSystem
        ));
        // User-namespace mapped root (nobody=65534) with 0o755 and !W_OK passes.
        assert!(is_safe_fixed_git_entry_meta(
            true,
            65534,
            65534,
            1001,
            0o755,
            false,
            FixedGitPathPolicy::StrictSystem
        ));
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            1001,
            1001,
            1001,
            0o755,
            true,
            FixedGitPathPolicy::StrictSystem
        ));
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            1001,
            1001,
            1001,
            0o555,
            false,
            FixedGitPathPolicy::StrictSystem
        ));
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            0,
            MACOS_ADMIN_GID,
            1001,
            0o775,
            false,
            FixedGitPathPolicy::StrictSystem
        ));
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            0,
            0,
            1001,
            0o777,
            true,
            FixedGitPathPolicy::StrictSystem
        ));
        // Arbitrary third-party UIDs (e.g. uid=1002 at 0755) must NEVER be trusted under StrictSystem.
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            1002,
            1002,
            1001,
            0o755,
            false,
            FixedGitPathPolicy::StrictSystem
        ));
        // ACL/group-writable detected via W_OK fails closed even when mode looks 0755.
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            0,
            0,
            1001,
            0o755,
            true,
            FixedGitPathPolicy::StrictSystem
        ));

        // MacOsHomebrewPrefix: allows root or euid with 0o755, AND standard Apple Silicon Homebrew
        // 0o775 owned by root/euid with gid == admin (80); rejects 0o002 (0777), non-admin 0o775,
        // third-party uids, and ACL-writable root 0o755 dirs.
        assert!(is_safe_fixed_git_entry_meta(
            true,
            501,
            20,
            501,
            0o755,
            true,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        assert!(is_safe_fixed_git_entry_meta(
            true,
            501,
            MACOS_ADMIN_GID,
            501,
            0o775,
            true,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        assert!(is_safe_fixed_git_entry_meta(
            true,
            0,
            MACOS_ADMIN_GID,
            501,
            0o775,
            true,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        assert!(is_safe_fixed_git_entry_meta(
            true,
            0,
            0,
            501,
            0o755,
            false,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            0,
            0,
            501,
            0o755,
            true,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        // Non-admin group-writable (e.g. staff=20 or wheel=0) must be rejected.
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            501,
            20,
            501,
            0o775,
            true,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            0,
            0,
            501,
            0o775,
            false,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        // World-writable 0777 must ALWAYS be rejected, even with owner + admin gid.
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            501,
            MACOS_ADMIN_GID,
            501,
            0o777,
            true,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        // Third-party owner must be rejected even with admin gid and 0775/0755.
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            502,
            MACOS_ADMIN_GID,
            501,
            0o775,
            false,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
        assert!(!is_safe_fixed_git_entry_meta(
            true,
            502,
            MACOS_ADMIN_GID,
            501,
            0o755,
            false,
            FixedGitPathPolicy::MacOsHomebrewPrefix
        ));
    }

    #[test]
    fn symlink_escape_out_of_homebrew_prefix_re_evaluates_to_strict_system() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let fake_brew = root.join("brew_prefix");
        let inside_bin = fake_brew.join("real_bin");
        let outside_ws = root.join("outside_workspace");
        std::fs::create_dir_all(&inside_bin).unwrap();
        std::fs::create_dir_all(&outside_ws).unwrap();
        std::fs::set_permissions(&fake_brew, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&inside_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&outside_ws, std::fs::Permissions::from_mode(0o755)).unwrap();

        let inside_git = inside_bin.join("git");
        std::fs::write(&inside_git, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&inside_git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let inside_git_link = fake_brew.join("git-ok");
        std::os::unix::fs::symlink(&inside_git, &inside_git_link).unwrap();

        let outside_git = outside_ws.join("git");
        std::fs::write(&outside_git, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&outside_git, std::fs::Permissions::from_mode(0o755)).unwrap();

        let escaped_dir_link = fake_brew.join("bin");
        std::os::unix::fs::symlink(&outside_ws, &escaped_dir_link).unwrap();
        let escaped_git_link = fake_brew.join("git");
        std::os::unix::fs::symlink(&outside_git, &escaped_git_link).unwrap();

        // Grant `MacOsHomebrewPrefix` to `fake_brew` (and user-owned tempdir ancestors so the
        // non-escaped control paths pass) and `StrictSystem` to system ancestors and `outside_ws`.
        let euid = crate::fs::effective_uid().unwrap();
        let policy_for = |p: &Path| {
            if p.starts_with(&fake_brew)
                || (fake_brew.starts_with(p)
                    && std::fs::symlink_metadata(p)
                        .map(|m| m.uid() == euid)
                        .unwrap_or(false))
            {
                FixedGitPathPolicy::MacOsHomebrewPrefix
            } else {
                FixedGitPathPolicy::StrictSystem
            }
        };
        let ancestors_non_writable = fake_brew.ancestors().all(|a| {
            std::fs::symlink_metadata(a)
                .map(|m| (m.permissions().mode() & 0o022) == 0)
                .unwrap_or(false)
        });
        if ancestors_non_writable {
            // Non-tautology control: dirs and symlinks staying inside `fake_brew` pass.
            assert_eq!(
                validate_fixed_git_path_dir(&inside_bin, policy_for).unwrap(),
                Some(inside_bin.clone())
            );
            assert_eq!(
                validate_fixed_git_executable(&inside_git_link, policy_for).unwrap(),
                Some(inside_git.clone())
            );
        }
        // Any symlink escaping `fake_brew` into `outside_ws` (user-owned 0755) must fail closed
        // under `StrictSystem` on `outside_workspace` itself.
        let dir_err = validate_fixed_git_path_dir(&escaped_dir_link, policy_for).unwrap_err();
        assert_eq!(dir_err.kind(), io::ErrorKind::PermissionDenied);
        if ancestors_non_writable {
            assert!(
                dir_err.to_string().contains("outside_workspace"),
                "expected failure on escaped target outside_workspace, got: {dir_err}"
            );
        }
        let exe_err = validate_fixed_git_executable(&escaped_git_link, policy_for).unwrap_err();
        assert_eq!(exe_err.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            exe_err.to_string().contains("outside_workspace"),
            "expected failure on escaped target outside_workspace, got: {exe_err}"
        );
        // Verify macOS prefix classifier restricts `MacOsHomebrewPrefix` strictly to Homebrew/local.
        assert_eq!(
            macos_fixed_git_path_policy_for_dir(Path::new("/opt/homebrew/bin")),
            FixedGitPathPolicy::MacOsHomebrewPrefix
        );
        assert_eq!(
            macos_fixed_git_path_policy_for_dir(Path::new("/opt/homebrew/Cellar/git/2.47/bin")),
            FixedGitPathPolicy::MacOsHomebrewPrefix
        );
        assert_eq!(
            macos_fixed_git_path_policy_for_dir(Path::new("/opt")),
            FixedGitPathPolicy::StrictSystem
        );
        assert_eq!(
            macos_fixed_git_path_policy_for_dir(Path::new("/Users/alice/ws")),
            FixedGitPathPolicy::StrictSystem
        );
    }

    #[test]
    fn fixed_git_path_overlap_checks_both_macos_and_linux_symmetrically() {
        for dir in MACOS_FIXED_GIT_PATH_DIRS {
            assert!(path_overlaps_fixed_git_dirs(
                Path::new(dir),
                MACOS_FIXED_GIT_PATH_DIRS
            ));
            assert!(path_overlaps_fixed_git_dirs(
                &Path::new(dir).join("git"),
                MACOS_FIXED_GIT_PATH_DIRS
            ));
        }
        assert!(path_overlaps_fixed_git_dirs(
            Path::new("/opt/homebrew"),
            MACOS_FIXED_GIT_PATH_DIRS
        ));
        assert!(path_overlaps_fixed_git_dirs(
            Path::new("/usr"),
            LINUX_FIXED_GIT_PATH_DIRS
        ));
        assert!(path_overlaps_fixed_git_dirs(
            Path::new("/"),
            LINUX_FIXED_GIT_PATH_DIRS
        ));
        assert!(!path_overlaps_fixed_git_dirs(
            Path::new("/usr/bin2"),
            LINUX_FIXED_GIT_PATH_DIRS
        ));
        assert!(!path_overlaps_fixed_git_dirs(
            Path::new("/opt/homebrew/bin-extra"),
            MACOS_FIXED_GIT_PATH_DIRS
        ));
    }

    #[test]
    fn real_host_fixed_git_path_dirs_validate_and_writable_dir_fails_closed() {
        let dirs = fixed_git_path_dirs();
        assert!(!dirs.is_empty());
        let mut found_any = false;
        for dir in dirs {
            let p = Path::new(dir);
            if validate_fixed_git_path_dir(p, fixed_git_path_policy_for_dir)
                .unwrap()
                .is_some()
            {
                found_any = true;
            }
        }
        assert!(
            found_any,
            "host must have at least one valid fixed git PATH dir"
        );

        let tmp = tempfile::tempdir().unwrap();
        let writable_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&writable_dir).unwrap();
        std::fs::set_permissions(&writable_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        for policy in [
            FixedGitPathPolicy::StrictSystem,
            FixedGitPathPolicy::MacOsHomebrewPrefix,
        ] {
            let err = validate_fixed_git_path_dir(&writable_dir, |_| policy).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        }
    }
}
