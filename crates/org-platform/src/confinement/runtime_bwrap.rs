//! Outer Linux Bubblewrap (`bwrap`) process confinement for managed agent runtimes whose
//! built-in Linux sandbox cannot be used (`T-A681` / `doc-35`).
//!
//! Keeps all Linux `bwrap` invocation details inside `org-platform` (ADR-0017 LNX-5).
//! Mount order is strictly enforced so deny rules always override grants:
//! 1. Read-only host root (`--ro-bind / /`), virtual `/dev` & `/proc`, private `/tmp`,
//!    isolated PID namespace (`--unshare-pid`), and dropped capabilities (`--cap-drop ALL`).
//!    `--new-session` is intentionally omitted because `org-supervise` already applies `SETSID`
//!    so the namespace PID-1 stays in the supervised process group (`kill_owned_group` kills the
//!    entire namespace atomically, including detached grandchildren). `--die-with-parent` is
//!    intentionally omitted because multi-threaded Tokio callers trigger Linux's thread-bound
//!    `PR_SET_PDEATHSIG` false kills.
//! 2. Explicit writable binds (`--bind <p> <p>`) for existing concrete non-symlink writable roots.
//! 3. Write-deny read-only overlays (`--ro-bind <p> <p>`) inside writable roots.
//! 4. Read-deny masks applied last: `--tmpfs <dir> --remount-ro <dir>` for real directories and
//!    `--ro-bind /dev/null <path>` for regular files/sockets/FIFOs.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// Fixed host path to Linux Bubblewrap.
pub const RUNTIME_BWRAP_BIN: &str = "/usr/bin/bwrap";

/// Host filesystem mounts and working directory for an office-owned outer OS runtime sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OuterSandboxConfig {
    /// Existing concrete directories mounted read-write (`--bind <p> <p>`).
    pub writable_roots: Vec<PathBuf>,
    /// Existing concrete paths remounted read-only (`--ro-bind <p> <p>`) after `writable_roots`.
    pub deny_write: Vec<PathBuf>,
    /// Existing concrete paths masked completely (real dirs via `--tmpfs + --remount-ro`,
    /// non-dirs via `--ro-bind /dev/null`) after all other mounts.
    pub deny_read: Vec<PathBuf>,
    /// Working directory inside the sandbox (`--chdir <cwd>`).
    pub cwd: PathBuf,
}

/// Whether this target OS supports office-owned outer OS runtime confinement.
pub fn outer_sandbox_supported() -> bool {
    cfg!(target_os = "linux")
}

/// Whether the host outer OS runtime confinement binary is installed and safe on this host.
pub fn outer_sandbox_available() -> bool {
    outer_sandbox_supported()
        && crate::fs::resolve_safe_executable_file(Path::new(RUNTIME_BWRAP_BIN)).is_some()
}

/// Wraps `(program, args)` in the host outer OS runtime sandbox (Linux `/usr/bin/bwrap`) using
/// `cfg`. Fails closed on unsupported targets (`Unsupported`) and when the sandbox binary is
/// absent or unsafe.
pub fn wrap_outer_sandbox(
    cfg: &OuterSandboxConfig,
    program: &Path,
    args: &[OsString],
) -> io::Result<(PathBuf, Vec<OsString>)> {
    if !outer_sandbox_supported() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "outer OS runtime confinement is only available on Linux",
        ));
    }
    let bwrap_exe = crate::fs::resolve_safe_executable_file(Path::new(RUNTIME_BWRAP_BIN))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "bubblewrap (/usr/bin/bwrap) is missing or unsafe",
            )
        })?;
    build_runtime_bwrap_args(&bwrap_exe, cfg, program, args)
}

/// Builds the `(bwrap_exe, argv)` launch tuple for `cfg`, `program`, and `args`.
///
/// Cross-platform pure-filesystem planner so unit tests verify mount ordering, descendant
/// collapsing, and symlink safety on every OS while [`wrap_outer_sandbox`] gates execution to
/// Linux hosts with a verified `/usr/bin/bwrap`.
pub fn build_runtime_bwrap_args(
    bwrap_exe: &Path,
    cfg: &OuterSandboxConfig,
    program: &Path,
    args: &[OsString],
) -> io::Result<(PathBuf, Vec<OsString>)> {
    if !bwrap_exe.is_absolute() || !program.is_absolute() || !cfg.cwd.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bwrap executable, program, and cwd must be absolute paths",
        ));
    }
    let cwd = cfg.cwd.canonicalize()?;
    if !cwd.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bwrap cwd must be an existing directory",
        ));
    }

    let (deny_read_dirs, deny_read_files) = classify_deny_read(&cfg.deny_read, &cwd)?;
    let writable_roots = collect_writable_roots(&cfg.writable_roots, &deny_read_dirs);
    let deny_write = collect_deny_write(&cfg.deny_write, &deny_read_dirs);

    let mut argv: Vec<OsString> = [
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--unshare-pid",
        "--cap-drop",
        "ALL",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();

    for path in &writable_roots {
        push_pair(&mut argv, "--bind", path, path);
    }
    for path in &deny_write {
        push_pair(&mut argv, "--ro-bind", path, path);
    }
    for dir in &deny_read_dirs {
        argv.push(OsString::from("--tmpfs"));
        argv.push(dir.as_os_str().to_os_string());
        argv.push(OsString::from("--remount-ro"));
        argv.push(dir.as_os_str().to_os_string());
    }
    let dev_null = Path::new("/dev/null");
    for file in &deny_read_files {
        push_pair(&mut argv, "--ro-bind", dev_null, file);
    }

    argv.push(OsString::from("--chdir"));
    argv.push(cwd.into_os_string());
    argv.push(OsString::from("--"));
    argv.push(program.as_os_str().to_os_string());
    argv.extend(args.iter().cloned());

    Ok((bwrap_exe.to_path_buf(), argv))
}

fn push_pair(argv: &mut Vec<OsString>, flag: &str, src: &Path, dst: &Path) {
    argv.push(OsString::from(flag));
    argv.push(src.as_os_str().to_os_string());
    argv.push(dst.as_os_str().to_os_string());
}

/// Canonicalizes only the parent directory so symlinked ancestors (e.g. `/var/run -> /run`) are
/// resolved for `bwrap` while leaf symlinks stay unfollowed (`lstat` semantics).
fn normalize_parent_keep_leaf(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path == Path::new("/") {
        return None;
    }
    let name = path.file_name()?;
    let parent = path.parent()?;
    let canon_parent = parent.canonicalize().ok()?;
    Some(canon_parent.join(name))
}

fn is_covered_by_dir(path: &Path, dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|dir| path.starts_with(dir))
}

fn is_strict_descendant_of(path: &Path, dirs: &[PathBuf]) -> bool {
    dirs.iter()
        .any(|dir| path != dir.as_path() && path.starts_with(dir))
}

fn push_unique(out: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !out.contains(&candidate) {
        out.push(candidate);
    }
}

fn classify_deny_read(
    raw_paths: &[PathBuf],
    cwd: &Path,
) -> io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for raw in raw_paths {
        let Some(norm) = normalize_parent_keep_leaf(raw) else {
            continue;
        };
        let Ok(meta) = std::fs::symlink_metadata(&norm) else {
            continue;
        };
        let ft = meta.file_type();
        if ft.is_dir() {
            if cwd.starts_with(&norm) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "deny_read directory mask covers session cwd",
                ));
            }
            push_unique(&mut dirs, norm);
        } else if ft.is_symlink() {
            // `bwrap --ro-bind /dev/null <symlink>` fails with ENOENT on Linux; mask the resolved
            // target when it exists and skip dangling symlinks (cannot be opened on read-only `/`).
            let Ok(target) = std::fs::canonicalize(&norm) else {
                continue;
            };
            if target == Path::new("/") {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "deny_read symlink resolves to filesystem root",
                ));
            }
            let Ok(target_meta) = std::fs::symlink_metadata(&target) else {
                continue;
            };
            if target_meta.file_type().is_dir() {
                if cwd.starts_with(&target) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "deny_read symlink target covers session cwd",
                    ));
                }
                push_unique(&mut dirs, target);
            } else {
                push_unique(&mut files, target);
            }
        } else {
            push_unique(&mut files, norm);
        }
    }

    // Collapse strict descendants covered by a masked real directory so `bwrap` never tries to
    // mount underneath a read-only `--tmpfs` directory (`TASK-333.94`).
    let all_dirs = dirs.clone();
    dirs.retain(|d| !is_strict_descendant_of(d, &all_dirs));
    files.retain(|f| !is_covered_by_dir(f, &dirs));

    Ok((dirs, files))
}

fn collect_writable_roots(raw_paths: &[PathBuf], deny_read_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for raw in raw_paths {
        let Some(norm) = normalize_parent_keep_leaf(raw) else {
            continue;
        };
        if norm == Path::new("/tmp") || is_covered_by_dir(&norm, deny_read_dirs) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&norm) else {
            continue;
        };
        // Never follow a leaf symlink when granting a writable bind mount.
        if meta.file_type().is_dir() {
            push_unique(&mut out, norm);
        }
    }
    out
}

fn collect_deny_write(raw_paths: &[PathBuf], deny_read_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for raw in raw_paths {
        let Some(norm) = normalize_parent_keep_leaf(raw) else {
            continue;
        };
        if is_covered_by_dir(&norm, deny_read_dirs) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&norm) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            let Ok(target) = std::fs::canonicalize(&norm) else {
                continue;
            };
            if target != Path::new("/") && !is_covered_by_dir(&target, deny_read_dirs) {
                push_unique(&mut out, target);
            }
        } else {
            push_unique(&mut out, norm);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn as_strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn build_args_orders_ro_root_writable_binds_deny_write_then_deny_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let ro_sub = ws.join("attachments");
        let secret_dir = root.join("protected");
        let secret_nested = secret_dir.join("vault.db");
        let secret_file = root.join("token.json");
        std::fs::create_dir_all(&ro_sub).unwrap();
        std::fs::create_dir_all(&secret_dir).unwrap();
        std::fs::write(&secret_nested, b"db").unwrap();
        std::fs::write(&secret_file, b"tok").unwrap();

        let cfg = OuterSandboxConfig {
            writable_roots: vec![ws.clone(), root.join("missing_wr")],
            deny_write: vec![ro_sub.clone(), secret_nested.clone()],
            deny_read: vec![
                secret_dir.clone(),
                secret_nested.clone(),
                secret_file.clone(),
                root.join("missing_dr"),
            ],
            cwd: ws.clone(),
        };
        let (exe, argv) = build_runtime_bwrap_args(
            Path::new(RUNTIME_BWRAP_BIN),
            &cfg,
            Path::new("/usr/local/bin/agy"),
            &[OsString::from("acp"), OsString::from("--stdio")],
        )
        .unwrap();
        assert_eq!(exe, PathBuf::from(RUNTIME_BWRAP_BIN));
        let s = as_strings(&argv);

        assert_eq!(
            &s[..12],
            [
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--unshare-pid",
                "--cap-drop",
                "ALL",
            ]
        );
        assert!(!s.contains(&"--new-session".to_owned()));
        assert!(!s.contains(&"--die-with-parent".to_owned()));

        let bind_idx = s.iter().position(|x| x == "--bind").unwrap();
        let ro_sub_str = ro_sub.display().to_string();
        let ro_sub_idx = s.iter().position(|x| x == &ro_sub_str).unwrap();
        let tmpfs_secret_idx = s
            .windows(4)
            .position(|w| {
                w == [
                    "--tmpfs",
                    &secret_dir.display().to_string(),
                    "--remount-ro",
                    &secret_dir.display().to_string(),
                ]
            })
            .unwrap();
        let file_mask_idx = s
            .windows(3)
            .position(|w| w == ["--ro-bind", "/dev/null", &secret_file.display().to_string()])
            .unwrap();
        let sep_idx = s.iter().position(|x| x == "--").unwrap();

        assert!(bind_idx < ro_sub_idx);
        assert!(ro_sub_idx < tmpfs_secret_idx);
        assert!(tmpfs_secret_idx < file_mask_idx);
        assert!(file_mask_idx < sep_idx);
        assert!(!s.contains(&secret_nested.display().to_string()));
        assert_eq!(
            &s[sep_idx..],
            ["--", "/usr/local/bin/agy", "acp", "--stdio"]
        );
    }

    #[test]
    fn build_args_handles_symlinks_and_refuses_cwd_mask() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let outside = root.join("outside");
        let secret = outside.join("secret.key");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(&secret, b"secret").unwrap();

        let wr_symlink = root.join("wr_link");
        let dr_symlink = root.join("dr_link");
        let dr_dangling = root.join("dr_dangling");
        std::os::unix::fs::symlink(&outside, &wr_symlink).unwrap();
        std::os::unix::fs::symlink(&secret, &dr_symlink).unwrap();
        std::os::unix::fs::symlink(root.join("does_not_exist"), &dr_dangling).unwrap();

        let cfg = OuterSandboxConfig {
            writable_roots: vec![ws.clone(), wr_symlink.clone()],
            deny_write: Vec::new(),
            deny_read: vec![dr_symlink.clone(), dr_dangling.clone()],
            cwd: ws.clone(),
        };
        let (_, argv) = build_runtime_bwrap_args(
            Path::new(RUNTIME_BWRAP_BIN),
            &cfg,
            Path::new("/usr/local/bin/agy"),
            &[],
        )
        .unwrap();
        let s = as_strings(&argv);
        assert!(!s.contains(&wr_symlink.display().to_string()));
        assert!(!s.contains(&dr_symlink.display().to_string()));
        assert!(!s.contains(&dr_dangling.display().to_string()));
        assert!(s
            .windows(3)
            .any(|w| w == ["--ro-bind", "/dev/null", &secret.display().to_string()]));

        // Masking an ancestor of `cwd` fails closed.
        let bad = OuterSandboxConfig {
            writable_roots: vec![ws.clone()],
            deny_write: Vec::new(),
            deny_read: vec![root.clone()],
            cwd: ws,
        };
        let err = build_runtime_bwrap_args(
            Path::new(RUNTIME_BWRAP_BIN),
            &bad,
            Path::new("/usr/local/bin/agy"),
            &[],
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn wrap_runtime_bwrap_refuses_on_non_linux() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = OuterSandboxConfig {
            writable_roots: Vec::new(),
            deny_write: Vec::new(),
            deny_read: Vec::new(),
            cwd: tmp.path().to_path_buf(),
        };
        let err = wrap_outer_sandbox(&cfg, Path::new("/bin/echo"), &[]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }
}
