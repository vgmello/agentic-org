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
//! 4. Ephemeral writable overlays (`--tmpfs <dir>`) that completely shadow host runtime config
//!    directories (such as host `$HOME/.gemini`) so no writes ever hit the host directory.
//! 5. Per-agent writable subdir binds (`--bind <src> <dst>`) and read-only host auth files
//!    (`--ro-bind <src> <dst>`) placed inside an ephemeral overlay.
//! 6. Read-deny masks applied last: `--tmpfs <dir> --remount-ro <dir>` for real directories and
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
    /// Existing concrete host directories shadowed by a fresh writable `--tmpfs <dir>` so the
    /// underlying host directory stays completely invisible and unwritable.
    pub ephemeral_overlays: Vec<PathBuf>,
    /// `(host_src_dir, sandbox_dst_dir)` pairs bind-mounted read-write inside an ephemeral
    /// overlay (e.g. per-agent `brain`/`conversations` backed by the agent's private home).
    pub overlay_writable_binds: Vec<(PathBuf, PathBuf)>,
    /// `(host_src_file, sandbox_dst_file)` pairs bind-mounted read-only inside an ephemeral
    /// overlay (e.g. a single host subscription OAuth token file).
    pub overlay_readonly_files: Vec<(PathBuf, PathBuf)>,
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
/// collapsing, ephemeral overlays, and symlink safety on every OS while [`wrap_outer_sandbox`]
/// gates execution to Linux hosts with a verified `/usr/bin/bwrap`.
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

    let (deny_read_dirs, mut deny_read_files) = classify_deny_read(&cfg.deny_read, &cwd)?;
    let ephemeral_overlays =
        collect_ephemeral_overlays(&cfg.ephemeral_overlays, &deny_read_dirs, &cwd)?;
    // Any host file strictly beneath an ephemeral `--tmpfs` overlay is already completely hidden
    // by the empty tmpfs; attempting to `--ro-bind /dev/null` on top of the tmpfs would either
    // fail or create spurious mountpoints inside the overlay.
    deny_read_files.retain(|f| !is_covered_by_dir(f, &ephemeral_overlays));

    let fixed_git_dirs = super::fixed_git_path_dirs();
    for wr in &cfg.writable_roots {
        if super::path_overlaps_fixed_git_dirs(wr, fixed_git_dirs) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "writable root overlaps office fixed git PATH directory",
            ));
        }
    }
    for overlay in &cfg.ephemeral_overlays {
        if super::path_overlaps_fixed_git_dirs(overlay, fixed_git_dirs) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ephemeral overlay overlaps office fixed git PATH directory",
            ));
        }
    }
    for (_, dst) in &cfg.overlay_writable_binds {
        if super::path_overlaps_fixed_git_dirs(dst, fixed_git_dirs) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "overlay writable bind destination overlaps office fixed git PATH directory",
            ));
        }
    }
    let writable_roots =
        collect_writable_roots(&cfg.writable_roots, &deny_read_dirs, &ephemeral_overlays);
    let mut raw_deny_write = cfg.deny_write.clone();
    for fixed in fixed_git_dirs {
        raw_deny_write.push(PathBuf::from(fixed));
    }
    let deny_write = collect_deny_write(&raw_deny_write, &deny_read_dirs, &ephemeral_overlays);
    let overlay_writable_binds = collect_overlay_binds(
        &cfg.overlay_writable_binds,
        &ephemeral_overlays,
        &deny_read_dirs,
        true,
    );
    let overlay_readonly_files = collect_overlay_binds(
        &cfg.overlay_readonly_files,
        &ephemeral_overlays,
        &deny_read_dirs,
        false,
    );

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
    for overlay in &ephemeral_overlays {
        argv.push(OsString::from("--tmpfs"));
        argv.push(overlay.as_os_str().to_os_string());
    }
    for (src, dst) in &overlay_writable_binds {
        push_pair(&mut argv, "--bind", src, dst);
    }
    for (src, dst) in &overlay_readonly_files {
        push_pair(&mut argv, "--ro-bind", src, dst);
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

/// Canonicalizes the longest existing ancestor of `path` and reattaches the remaining plain
/// relative tail, used for mount destinations inside an ephemeral `--tmpfs` overlay where
/// intermediate directories do not yet exist on the host.
fn normalize_overlay_destination(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path == Path::new("/") {
        return None;
    }
    let mut tail = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(canon) = cur.canonicalize() {
            let mut out = canon;
            for seg in tail.into_iter().rev() {
                out.push(seg);
            }
            return Some(out);
        }
        let name = cur.file_name()?;
        tail.push(name.to_os_string());
        cur = cur.parent()?;
    }
}

fn is_covered_by_dir(path: &Path, dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|dir| path.starts_with(dir))
}

fn is_strict_descendant_of(path: &Path, dirs: &[PathBuf]) -> bool {
    dirs.iter()
        .any(|dir| path != dir.as_path() && path.starts_with(dir))
}

fn push_unique<T: PartialEq>(out: &mut Vec<T>, candidate: T) {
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

fn collect_ephemeral_overlays(
    raw_paths: &[PathBuf],
    deny_read_dirs: &[PathBuf],
    cwd: &Path,
) -> io::Result<Vec<PathBuf>> {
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
        if !meta.file_type().is_dir() {
            continue;
        }
        if cwd.starts_with(&norm) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ephemeral overlay covers session cwd",
            ));
        }
        push_unique(&mut out, norm);
    }
    let all = out.clone();
    out.retain(|d| !is_strict_descendant_of(d, &all));
    Ok(out)
}

fn collect_overlay_binds(
    pairs: &[(PathBuf, PathBuf)],
    ephemeral_overlays: &[PathBuf],
    deny_read_dirs: &[PathBuf],
    expect_dir: bool,
) -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::new();
    for (raw_src, raw_dst) in pairs {
        let Some(src) = normalize_parent_keep_leaf(raw_src) else {
            continue;
        };
        let Some(dst) = normalize_overlay_destination(raw_dst) else {
            continue;
        };
        if !is_strict_descendant_of(&dst, ephemeral_overlays)
            || is_covered_by_dir(&dst, deny_read_dirs)
            || is_covered_by_dir(&src, deny_read_dirs)
        {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&src) else {
            continue;
        };
        // Never follow a leaf symlink on overlay mount sources.
        let type_ok = if expect_dir {
            meta.file_type().is_dir()
        } else {
            meta.file_type().is_file()
        };
        if type_ok {
            push_unique(&mut out, (src, dst));
        }
    }
    out
}

fn collect_writable_roots(
    raw_paths: &[PathBuf],
    deny_read_dirs: &[PathBuf],
    ephemeral_overlays: &[PathBuf],
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for raw in raw_paths {
        let Some(norm) = normalize_parent_keep_leaf(raw) else {
            continue;
        };
        if norm == Path::new("/tmp")
            || is_covered_by_dir(&norm, deny_read_dirs)
            || is_covered_by_dir(&norm, ephemeral_overlays)
        {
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

fn collect_deny_write(
    raw_paths: &[PathBuf],
    deny_read_dirs: &[PathBuf],
    ephemeral_overlays: &[PathBuf],
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for raw in raw_paths {
        let Some(norm) = normalize_parent_keep_leaf(raw) else {
            continue;
        };
        if is_covered_by_dir(&norm, deny_read_dirs) || is_covered_by_dir(&norm, ephemeral_overlays)
        {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&norm) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            let Ok(target) = std::fs::canonicalize(&norm) else {
                continue;
            };
            if target != Path::new("/")
                && !is_covered_by_dir(&target, deny_read_dirs)
                && !is_covered_by_dir(&target, ephemeral_overlays)
            {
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
    fn build_args_orders_ro_root_writable_binds_deny_write_overlays_then_deny_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let ro_sub = ws.join("attachments");
        let host_gemini = root.join("host_gemini");
        let host_oauth = host_gemini.join("antigravity-cli/antigravity-oauth-token");
        let host_other_cred = host_gemini.join("oauth_creds.json");
        let agent_brain = ws.join(".gemini/antigravity-cli/brain");
        let secret_dir = root.join("protected");
        let secret_nested = secret_dir.join("vault.db");
        let secret_file = root.join("token.json");
        for d in [
            &ro_sub,
            host_oauth.parent().unwrap(),
            &agent_brain,
            &secret_dir,
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(&host_oauth, b"oauth").unwrap();
        std::fs::write(&host_other_cred, b"other").unwrap();
        std::fs::write(&secret_nested, b"db").unwrap();
        std::fs::write(&secret_file, b"tok").unwrap();

        let overlay_brain_dst = host_gemini.join("antigravity-cli/brain");
        let cfg = OuterSandboxConfig {
            writable_roots: vec![ws.clone(), root.join("missing_wr")],
            deny_write: vec![ro_sub.clone(), secret_nested.clone(), host_oauth.clone()],
            deny_read: vec![
                secret_dir.clone(),
                secret_nested.clone(),
                secret_file.clone(),
                host_other_cred.clone(),
                root.join("missing_dr"),
            ],
            ephemeral_overlays: vec![host_gemini.clone()],
            overlay_writable_binds: vec![(agent_brain.clone(), overlay_brain_dst.clone())],
            overlay_readonly_files: vec![(host_oauth.clone(), host_oauth.clone())],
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
        let ro_sub_idx = s
            .iter()
            .position(|x| x == &ro_sub.display().to_string())
            .unwrap();
        let overlay_idx = s
            .windows(2)
            .position(|w| w == ["--tmpfs", &host_gemini.display().to_string()])
            .unwrap();
        let brain_bind_idx = s
            .windows(3)
            .position(|w| {
                w == [
                    "--bind",
                    &agent_brain.display().to_string(),
                    &overlay_brain_dst.display().to_string(),
                ]
            })
            .unwrap();
        let oauth_ro_idx = s
            .windows(3)
            .position(|w| {
                w == [
                    "--ro-bind",
                    &host_oauth.display().to_string(),
                    &host_oauth.display().to_string(),
                ]
            })
            .unwrap();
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
        assert!(ro_sub_idx < overlay_idx);
        assert!(overlay_idx < brain_bind_idx);
        assert!(brain_bind_idx < oauth_ro_idx);
        assert!(oauth_ro_idx < tmpfs_secret_idx);
        assert!(tmpfs_secret_idx < file_mask_idx);
        assert!(file_mask_idx < sep_idx);
        // Host credential file under ephemeral overlay is already hidden by `--tmpfs`.
        assert!(!s.contains(&host_other_cred.display().to_string()));
        assert!(!s.contains(&secret_nested.display().to_string()));
        assert_eq!(
            &s[sep_idx..],
            ["--", "/usr/local/bin/agy", "acp", "--stdio"]
        );
    }

    #[test]
    fn build_args_handles_symlinks_and_refuses_cwd_mask_or_overlay() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        let outside = root.join("outside");
        let overlay = root.join("overlay");
        let secret = outside.join("secret.key");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&overlay).unwrap();
        std::fs::write(&secret, b"secret").unwrap();

        let wr_symlink = root.join("wr_link");
        let dr_symlink = root.join("dr_link");
        let dr_dangling = root.join("dr_dangling");
        let overlay_src_symlink = root.join("ov_link");
        std::os::unix::fs::symlink(&outside, &wr_symlink).unwrap();
        std::os::unix::fs::symlink(&secret, &dr_symlink).unwrap();
        std::os::unix::fs::symlink(root.join("does_not_exist"), &dr_dangling).unwrap();
        std::os::unix::fs::symlink(&outside, &overlay_src_symlink).unwrap();

        let cfg = OuterSandboxConfig {
            writable_roots: vec![ws.clone(), wr_symlink.clone()],
            deny_write: Vec::new(),
            deny_read: vec![dr_symlink.clone(), dr_dangling.clone()],
            ephemeral_overlays: vec![overlay.clone()],
            overlay_writable_binds: vec![(overlay_src_symlink.clone(), overlay.join("brain"))],
            overlay_readonly_files: vec![(dr_symlink.clone(), overlay.join("tok"))],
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
        assert!(!s.contains(&overlay_src_symlink.display().to_string()));
        assert!(s
            .windows(3)
            .any(|w| w == ["--ro-bind", "/dev/null", &secret.display().to_string()]));

        // Masking or overlaying an ancestor of `cwd` fails closed.
        let bad = OuterSandboxConfig {
            writable_roots: vec![ws.clone()],
            deny_write: Vec::new(),
            deny_read: vec![root.clone()],
            ephemeral_overlays: Vec::new(),
            overlay_writable_binds: Vec::new(),
            overlay_readonly_files: Vec::new(),
            cwd: ws.clone(),
        };
        assert_eq!(
            build_runtime_bwrap_args(
                Path::new(RUNTIME_BWRAP_BIN),
                &bad,
                Path::new("/usr/local/bin/agy"),
                &[],
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidInput
        );

        let bad_overlay = OuterSandboxConfig {
            writable_roots: Vec::new(),
            deny_write: Vec::new(),
            deny_read: Vec::new(),
            ephemeral_overlays: vec![root],
            overlay_writable_binds: Vec::new(),
            overlay_readonly_files: Vec::new(),
            cwd: ws,
        };
        assert_eq!(
            build_runtime_bwrap_args(
                Path::new(RUNTIME_BWRAP_BIN),
                &bad_overlay,
                Path::new("/usr/local/bin/agy"),
                &[],
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn wrap_runtime_bwrap_refuses_on_non_linux() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = OuterSandboxConfig {
            writable_roots: Vec::new(),
            deny_write: Vec::new(),
            deny_read: Vec::new(),
            ephemeral_overlays: Vec::new(),
            overlay_writable_binds: Vec::new(),
            overlay_readonly_files: Vec::new(),
            cwd: tmp.path().to_path_buf(),
        };
        let err = wrap_outer_sandbox(&cfg, Path::new("/bin/echo"), &[]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn build_args_refuses_overlays_and_overlay_binds_overlapping_fixed_git_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = root.join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        for bad_target in super::super::fixed_git_path_dirs()
            .iter()
            .copied()
            .chain(["/usr", "/"])
        {
            let target = PathBuf::from(bad_target);
            let bad_overlay = OuterSandboxConfig {
                writable_roots: vec![ws.clone()],
                deny_write: Vec::new(),
                deny_read: Vec::new(),
                ephemeral_overlays: vec![target.clone()],
                overlay_writable_binds: Vec::new(),
                overlay_readonly_files: Vec::new(),
                cwd: ws.clone(),
            };
            assert_eq!(
                build_runtime_bwrap_args(
                    Path::new(RUNTIME_BWRAP_BIN),
                    &bad_overlay,
                    Path::new("/usr/bin/true"),
                    &[],
                )
                .unwrap_err()
                .kind(),
                io::ErrorKind::InvalidInput,
                "ephemeral_overlays overlapping `{bad_target}` must fail closed"
            );

            let bad_bind = OuterSandboxConfig {
                writable_roots: vec![ws.clone()],
                deny_write: Vec::new(),
                deny_read: Vec::new(),
                ephemeral_overlays: Vec::new(),
                overlay_writable_binds: vec![(ws.clone(), target)],
                overlay_readonly_files: Vec::new(),
                cwd: ws.clone(),
            };
            assert_eq!(
                build_runtime_bwrap_args(
                    Path::new(RUNTIME_BWRAP_BIN),
                    &bad_bind,
                    Path::new("/usr/bin/true"),
                    &[],
                )
                .unwrap_err()
                .kind(),
                io::ErrorKind::InvalidInput,
                "overlay_writable_binds dst overlapping `{bad_target}` must fail closed"
            );
        }
    }
}
