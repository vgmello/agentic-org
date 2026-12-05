//! Single security choke-point for [`crate::GitRunner`]: validates fixed Git `PATH` entries and
//! enforces canonical office-only repository config before every `git` invocation (`TASK-349`).

use std::fs;
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

use org_platform::confinement::{
    validate_fixed_git_executable, validate_fixed_git_path_dir, FixedGitPathPolicy,
};

use crate::GitError;

/// Upper bound when reading canonical office Git metadata files (`config`, `alternates`).
const MAX_CANONICAL_META_BYTES: u64 = 4096;

/// Validates every directory in `dirs` under `policy_for`, omits absent entries, fails closed on
/// any writable/untrusted/non-directory entry, and resolves the first safe `git` binary.
pub(crate) fn resolve_hardened_git_env(
    dirs: &[&str],
    policy_for: impl Fn(&Path) -> FixedGitPathPolicy,
) -> Result<(PathBuf, String), GitError> {
    if dirs.is_empty() {
        return Err(GitError::UnsupportedGit(
            "no fixed system git PATH directories configured for this platform".into(),
        ));
    }
    let mut validated_dirs: Vec<String> = Vec::new();
    let mut git_bin: Option<PathBuf> = None;

    for raw_dir in dirs {
        let dir = Path::new(raw_dir);
        let Some(canon_dir) = validate_fixed_git_path_dir(dir, &policy_for).map_err(|err| {
            GitError::SecurityViolation(format!(
                "refusing unsafe or writable fixed git PATH entry `{raw_dir}`: {err}"
            ))
        })?
        else {
            continue;
        };
        let canon_str = canon_dir
            .to_str()
            .ok_or_else(|| {
                GitError::SecurityViolation(format!(
                    "fixed git PATH entry `{raw_dir}` resolved to non-UTF-8 path"
                ))
            })?
            .to_owned();
        if !validated_dirs.contains(&canon_str) {
            validated_dirs.push(canon_str);
        }
        if git_bin.is_none() {
            let candidate = canon_dir.join("git");
            if let Some(resolved) =
                validate_fixed_git_executable(&candidate, &policy_for).map_err(|err| {
                    GitError::SecurityViolation(format!(
                        "refusing unsafe or writable git executable `{}`: {err}",
                        candidate.display()
                    ))
                })?
            {
                git_bin = Some(resolved);
            }
        }
    }

    let git_bin = git_bin.ok_or_else(|| {
        GitError::UnsupportedGit("git binary not found in validated fixed system PATH".into())
    })?;
    Ok((git_bin, validated_dirs.join(":")))
}

/// Reads an existing regular file without following symlinks or blocking on FIFOs
/// (`O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`, `fstat` regular-file check, bounded read).
///
/// Returns `Ok(None)` when the file does not exist (`NotFound`), and
/// `Err(GitError::SecurityViolation)` for symlinks (`ELOOP`), non-regular files, traversal paths,
/// or oversized files.
pub(crate) fn read_regular_file_bounded(
    path: &Path,
    label: &str,
) -> Result<Option<Vec<u8>>, GitError> {
    if path.as_os_str().is_empty() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(GitError::SecurityViolation(format!(
            "invalid {label} path: {}",
            path.display()
        )));
    }
    let norm: PathBuf = path.components().collect();
    let file = match org_platform::fs::open_nofollow_ro(&norm) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) if err.raw_os_error() == Some(org_platform::fs::ELOOP) => {
            return Err(GitError::SecurityViolation(format!(
                "refusing symbolic link at {label}: {}",
                norm.display()
            )));
        }
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::IsADirectory
            ) =>
        {
            return Err(GitError::SecurityViolation(format!(
                "refusing non-regular file at {label}: {}",
                norm.display()
            )));
        }
        Err(err) => return Err(GitError::io(&norm, err)),
    };
    let meta = file.metadata().map_err(|err| GitError::io(&norm, err))?;
    if !meta.file_type().is_file() {
        return Err(GitError::SecurityViolation(format!(
            "refusing non-regular file at {label}: {}",
            norm.display()
        )));
    }
    let mut buf = Vec::new();
    file.take(MAX_CANONICAL_META_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|err| GitError::io(&norm, err))?;
    if buf.len() as u64 > MAX_CANONICAL_META_BYTES {
        return Err(GitError::SecurityViolation(format!(
            "{label} exceeds canonical size bound: {}",
            norm.display()
        )));
    }
    Ok(Some(buf))
}

/// Exact canonical `<cache>/config` bytes when `shared_group` is false (`doc-35`).
pub(crate) const CANONICAL_CACHE_CONFIG_PRIVATE: &str =
    "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = true\n";

/// Exact canonical `<cache>/config` bytes when `shared_group` is true (`doc-35`).
pub(crate) const CANONICAL_CACHE_CONFIG_SHARED: &str =
    "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = true\n\tsharedRepository = group\n";

/// Exact canonical `<worktree>/.git/config` bytes (`doc-35`).
pub(crate) const LOCAL_WORKTREE_CONFIG: &str =
    "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n";

pub(crate) fn is_canonical_office_config(bytes: &[u8]) -> bool {
    bytes == CANONICAL_CACHE_CONFIG_PRIVATE.as_bytes()
        || bytes == CANONICAL_CACHE_CONFIG_SHARED.as_bytes()
        || bytes == LOCAL_WORKTREE_CONFIG.as_bytes()
}

/// Fail-closed choke-point executed by [`crate::GitRunner`] before spawning any `git` process.
///
/// Rejects:
/// - any `.git` entry planted inside `clean_home`,
/// - `work_tree` without an explicit `git_dir` (prevents implicit `.git` discovery),
/// - traversal components or symlinks at `git_dir`,
/// - forbidden sidecar config/redirect files (`config.worktree`, `commondir`),
/// - missing, symlinked, non-regular, or non-canonical `<git_dir>/config` (blocks all
///   `url.*.insteadOf` / `pushInsteadOf`, `http.proxy`, `http.<url>.*`, `core.sshCommand`,
///   `remote.*.url`, `include` / `includeIf`, `credential.<url>.helper`, and any other untrusted
///   repository config).
pub(crate) fn validate_git_dir_for_runner(
    clean_home: &Path,
    git_dir: Option<&Path>,
    work_tree: Option<&Path>,
    args: &[&str],
) -> Result<(), GitError> {
    if fs::symlink_metadata(clean_home.join(".git")).is_ok() {
        return Err(GitError::SecurityViolation(
            "office git clean_home must not contain a .git entry".into(),
        ));
    }
    let Some(dir) = git_dir else {
        if work_tree.is_some() {
            return Err(GitError::InvalidInput(
                "work_tree requires an explicit git_dir".into(),
            ));
        }
        return Ok(());
    };
    if dir.as_os_str().is_empty() || dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(GitError::SecurityViolation(
            "git_dir must not be empty or contain traversal components".into(),
        ));
    }
    let norm_dir: PathBuf = dir.components().collect();
    let is_init = args.first() == Some(&"init");
    match fs::symlink_metadata(&norm_dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound && is_init => return Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(GitError::SecurityViolation(format!(
                "git_dir does not exist: {}",
                norm_dir.display()
            )));
        }
        Err(err) => return Err(GitError::io(&norm_dir, err)),
        Ok(meta) if !meta.file_type().is_dir() => {
            return Err(GitError::SecurityViolation(format!(
                "git_dir must be a real directory (not a symlink or file): {}",
                norm_dir.display()
            )));
        }
        Ok(_) => {}
    }

    for forbidden in ["config.worktree", "commondir"] {
        let sidecar = norm_dir.join(forbidden);
        match fs::symlink_metadata(&sidecar) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(GitError::io(&sidecar, err)),
            Ok(_) => {
                return Err(GitError::SecurityViolation(format!(
                    "forbidden sidecar `{forbidden}` present in git_dir {}",
                    norm_dir.display()
                )));
            }
        }
    }

    let config_path = norm_dir.join("config");
    match read_regular_file_bounded(&config_path, "repository config")? {
        None if is_init => Ok(()),
        None => Err(GitError::SecurityViolation(format!(
            "missing repository config at {}",
            config_path.display()
        ))),
        Some(bytes) if is_canonical_office_config(&bytes) => Ok(()),
        Some(_) => Err(GitError::SecurityViolation(format!(
            "untrusted repository config at {}",
            config_path.display()
        ))),
    }
}
