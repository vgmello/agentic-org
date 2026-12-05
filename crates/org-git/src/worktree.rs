//! Isolated per-task worktrees, branch naming, non-force office push, closure cleanup,
//! checkpoint bundles, and sandbox allow/deny rules (`doc-35`, `FC-103`, `FC-140`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::cache::{fetch_cache, verify_cache_integrity};
use crate::runner::{AllowedProtocol, GitCredential, GitRunner, RemoteSpec};
use crate::GitError;

/// Result of creating a per-task worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeCreated {
    pub branch: String,
    pub base_commit: String,
    pub worktree_path: PathBuf,
    pub admin_dir_name: String,
}

/// Result of a verified office push of a task branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushResult {
    pub branch: String,
    pub commit: String,
}

/// Outcome of post-closure worktree cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupOutcome {
    pub tag_name: String,
    pub head_commit: String,
    pub merged: bool,
    /// Approximate bytes reclaimed on disk from the removed worktree directory (including ignored
    /// build outputs such as `target/` and `node_modules/`, never following symlinks).
    pub freed_bytes: u64,
}

/// Policy controls for [`cleanup_worktree`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CleanupOptions<'a> {
    /// When `Some`, refuse cleanup unless worktree `HEAD` matches this exact commit SHA
    /// (`review.merge` approved-commit pinning).
    pub approved_head: Option<&'a str>,
    /// When `Some` and the branch was never pushed (`!on_remote`) with `HEAD` still equal to this
    /// recorded base commit (zero commits made, e.g. cancelled before work), skip pushing a remote
    /// `merged/` tag and clean up local state only.
    pub base_commit: Option<&'a str>,
    pub shared_group: bool,
}

/// Derived sandbox writable roots and fixed write denies for one task worktree (`doc-35`, `FC-103`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxRules {
    pub writable_roots: Vec<PathBuf>,
    pub fixed_write_denies: Vec<PathBuf>,
    pub readable_cache: PathBuf,
}

/// Produces a lowercase ASCII branch slug from a task title.
pub fn slugify_branch_suffix(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 36 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "work".to_owned()
    } else {
        trimmed
    }
}

/// Validates a 40-char (SHA-1) or 64-char (SHA-256) lowercase hex commit OID.
pub fn validate_commit_oid(oid: &str) -> Result<(), GitError> {
    let valid_len = oid.len() == 40 || oid.len() == 64;
    if !valid_len || !oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(GitError::InvalidInput(
            "commit OID must be 40 or 64 lowercase hex characters".into(),
        ));
    }
    Ok(())
}

/// Validates a full or branch ref name via `git check-ref-format`.
pub fn check_ref_format(runner: &GitRunner, full_ref: &str) -> Result<(), GitError> {
    if full_ref.is_empty() || full_ref.starts_with('-') {
        return Err(GitError::InvalidInput(format!("invalid ref `{full_ref}`")));
    }
    let out = runner.run(
        None,
        None,
        AllowedProtocol::None,
        &GitCredential::None,
        &["check-ref-format", full_ref],
    )?;
    if out.status != 0 {
        return Err(GitError::InvalidInput(format!(
            "ref `{full_ref}` failed git check-ref-format"
        )));
    }
    Ok(())
}

/// Selects a unique `task/<key>-<slug>` branch name not used by local/remote branches,
/// `merged/`/`archive/` tags, or `taken_branches` (`doc-35`).
pub fn choose_unique_task_branch(
    runner: &GitRunner,
    cache_dir: &Path,
    task_key: &str,
    title: &str,
    taken_branches: &BTreeSet<String>,
) -> Result<String, GitError> {
    let existing = list_cache_refs(runner, cache_dir)?;
    let slug = slugify_branch_suffix(title);
    let base = format!("task/{task_key}-{slug}");
    for suffix in 1u32..1000 {
        let candidate = if suffix == 1 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        let full_head = format!("refs/heads/{candidate}");
        check_ref_format(runner, &full_head)?;
        let collides = taken_branches.contains(&candidate)
            || existing.contains(&full_head)
            || existing.contains(&format!("refs/remotes/origin/{candidate}"))
            || existing.contains(&format!("refs/tags/merged/{candidate}"))
            || existing.contains(&format!("refs/tags/archive/{candidate}"));
        if !collides {
            return Ok(candidate);
        }
    }
    Err(GitError::Conflict(
        "could not find unique task branch name".into(),
    ))
}

fn list_cache_refs(runner: &GitRunner, cache_dir: &Path) -> Result<BTreeSet<String>, GitError> {
    let out = runner.run(
        Some(cache_dir),
        None,
        AllowedProtocol::None,
        &GitCredential::None,
        &["for-each-ref", "--format=%(refname)"],
    )?;
    if out.status != 0 {
        return Ok(BTreeSet::new());
    }
    Ok(out.stdout.lines().map(str::to_owned).collect())
}

/// Resolves the commit OID of `refs/remotes/origin/<branch>` in `cache_dir`.
pub fn resolve_remote_branch_commit(
    runner: &GitRunner,
    cache_dir: &Path,
    branch: &str,
) -> Result<String, GitError> {
    let ref_name = format!("refs/remotes/origin/{branch}");
    check_ref_format(runner, &ref_name)?;
    let out = runner.run(
        Some(cache_dir),
        None,
        AllowedProtocol::None,
        &GitCredential::None,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{ref_name}^{{commit}}"),
        ],
    )?;
    if out.status != 0 {
        return Err(GitError::RemoteUnavailable(format!(
            "integration_branch_missing: `{branch}` not found in cache"
        )));
    }
    Ok(out.stdout.trim().to_owned())
}

/// Initializes a task repository at the selected commit using the shared cache as its object alternate.
pub fn create_worktree(
    runner: &GitRunner,
    cache_dir: &Path,
    worktree_dir: &Path,
    branch: &str,
    base_commit: &str,
    shared_group: bool,
) -> Result<WorktreeCreated, GitError> {
    if !branch.starts_with("task/") {
        return Err(GitError::InvalidInput(
            "task worktree branch must start with `task/`".into(),
        ));
    }
    validate_commit_oid(base_commit)?;
    check_ref_format(runner, &format!("refs/heads/{branch}"))?;
    verify_cache_integrity(cache_dir, shared_group)?;
    if fs::symlink_metadata(worktree_dir).is_ok() {
        return Err(GitError::Conflict("worktree path already exists".into()));
    }
    if let Some(parent) = worktree_dir.parent() {
        crate::create_git_dirs(parent, shared_group)?;
    }
    fs::create_dir(worktree_dir).map_err(|e| GitError::io(worktree_dir, e))?;
    let admin_dir_name = ".git".to_owned();
    let initialize = || {
        let git_dir = worktree_dir.join(&admin_dir_name);
        let run = |args: &[&str]| {
            runner.run_checked(
                Some(&git_dir),
                Some(worktree_dir),
                AllowedProtocol::None,
                &GitCredential::None,
                args,
            )
        };
        run(&["init", "--template=", "-b", branch])?;
        for guard in ["hooks", "info", "objects/info", "refs/replace"] {
            crate::create_git_dirs(&git_dir.join(guard), shared_group)?;
        }
        let config = git_dir.join("config");
        fs::write(&config, LOCAL_CONFIG).map_err(|e| GitError::io(config, e))?;
        let alternate = git_dir.join("objects/info/alternates");
        fs::write(&alternate, alternate_contents(cache_dir)?)
            .map_err(|e| GitError::io(alternate, e))?;
        crate::tracking::attach(cache_dir, &git_dir)?;
        sanitize_worktree_links(cache_dir, &admin_dir_name, worktree_dir)?;
        let tags = runner.run_checked(
            Some(cache_dir),
            None,
            AllowedProtocol::None,
            &GitCredential::None,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/tags",
            ],
        )?;
        for tag in tags.lines() {
            let (name, oid) = tag
                .split_once(' ')
                .ok_or_else(|| GitError::InvalidInput("malformed cached tag".into()))?;
            run(&["update-ref", name, oid])?;
        }
        run(&["reset", "--hard", base_commit])?;
        Ok(())
    };
    if let Err(error) = initialize() {
        let _ = fs::remove_dir_all(worktree_dir);
        return Err(error);
    }

    Ok(WorktreeCreated {
        branch: branch.to_owned(),
        base_commit: base_commit.to_owned(),
        worktree_path: worktree_dir.to_path_buf(),
        admin_dir_name,
    })
}

/// Discards a newly prepared clone if recording its workspace fails.
pub fn rollback_created_worktree(worktree_dir: &Path) {
    let _ = fs::remove_dir_all(worktree_dir);
}

const LOCAL_CONFIG: &str = crate::guard::LOCAL_WORKTREE_CONFIG;

fn alternate_contents(cache_dir: &Path) -> Result<String, GitError> {
    let objects = cache_dir.join("objects");
    let objects = fs::canonicalize(&objects).map_err(|e| GitError::io(objects, e))?;
    let path = objects
        .to_str()
        .filter(|s| !s.contains(['\n', '\r']))
        .ok_or_else(|| GitError::InvalidInput("invalid alternate object directory".into()))?;
    Ok(format!("{path}\n"))
}

/// Validate the office-owned metadata before opening an isolated task repository.
pub fn sanitize_worktree_links(
    cache_dir: &Path,
    admin_dir_name: &str,
    worktree_dir: &Path,
) -> Result<(), GitError> {
    let git = worktree_dir.join(".git");
    if admin_dir_name != ".git" || fs::symlink_metadata(&git).is_ok_and(|meta| meta.is_file()) {
        return Err(GitError::Conflict(format!(
            "legacy linked worktree at {} was preserved untouched. Use the previous office version to push and archive it before preparing an isolated clone.",
            worktree_dir.display()
        )));
    }
    for dir in [
        worktree_dir.to_owned(),
        git.clone(),
        git.join("objects"),
        git.join("objects/info"),
        git.join("refs"),
    ] {
        if !fs::symlink_metadata(&dir)
            .map_err(|e| GitError::io(&dir, e))?
            .is_dir()
        {
            return Err(GitError::SecurityViolation(format!(
                "invalid Git directory {}",
                dir.display()
            )));
        }
    }
    crate::cache::verify_packed_refs(&git)?;
    crate::tracking::verify(cache_dir, &git)?;
    let alternate = alternate_contents(cache_dir)?;
    for (name, expected) in [
        ("config", LOCAL_CONFIG),
        ("objects/info/alternates", alternate.as_str()),
    ] {
        let path = git.join(name);
        match crate::guard::read_regular_file_bounded(&path, name)? {
            Some(actual) if actual == expected.as_bytes() => {}
            Some(_) => {
                return Err(GitError::SecurityViolation(format!(
                    "unexpected local {name}"
                )));
            }
            None => {
                return Err(GitError::io(
                    &path,
                    std::io::Error::new(std::io::ErrorKind::NotFound, "missing local git metadata"),
                ));
            }
        }
    }
    match fs::symlink_metadata(git.join("info")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(GitError::io(git.join("info"), e)),
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => return Err(GitError::SecurityViolation("unexpected local info".into())),
    }
    for name in [
        "commondir",
        "config.worktree",
        "info/grafts",
        "objects/info/http-alternates",
        "shallow",
    ] {
        let path = git.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(GitError::io(path, e)),
            Ok(_) => {
                return Err(GitError::SecurityViolation(format!(
                    "forbidden local {name}"
                )))
            }
        }
    }
    for name in ["hooks", "refs/replace"] {
        let path = git.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(GitError::io(path, e)),
            Ok(meta) if meta.file_type().is_dir() && !directory_has_entries(&path)? => {}
            Ok(_) => {
                return Err(GitError::SecurityViolation(format!(
                    "forbidden local {name}"
                )))
            }
        }
    }
    Ok(())
}

/// Import an exact workspace commit into the office cache without publishing a ref.
pub fn import_workspace_commit(
    runner: &GitRunner,
    cache_dir: &Path,
    worktree_dir: &Path,
    head_oid: &str,
) -> Result<(), GitError> {
    sanitize_worktree_links(cache_dir, ".git", worktree_dir)?;
    validate_commit_oid(head_oid)?;
    let source_path = worktree_dir.join(".git");
    let source = source_path
        .to_str()
        .ok_or_else(|| GitError::InvalidInput("non-UTF8 Git directory".into()))?;
    runner.run_checked(
        Some(cache_dir),
        None,
        AllowedProtocol::File,
        &GitCredential::None,
        &[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--",
            source,
            head_oid,
        ],
    )?;
    Ok(())
}

/// Pushes a recorded task branch by commit OID (never force-push, never default/integration
/// branch, verifies `base_commit` ancestry, updates `refs/remotes/origin/<branch>`) (`doc-35`).
pub fn push_task_branch(
    runner: &GitRunner,
    paths: (&Path, &Path),
    remote: &RemoteSpec,
    branch: &str,
    base_commit: &str,
    forbidden_branches: &BTreeSet<String>,
    shared_group: bool,
) -> Result<PushResult, GitError> {
    let (cache_dir, worktree_dir) = paths;
    if !branch.starts_with("task/") {
        return Err(GitError::SecurityViolation(format!(
            "refusing to push non-task branch `{branch}`"
        )));
    }
    if forbidden_branches.contains(branch) {
        return Err(GitError::SecurityViolation(format!(
            "refusing to push protected/integration branch `{branch}`"
        )));
    }
    validate_commit_oid(base_commit)?;
    let full_ref = format!("refs/heads/{branch}");
    check_ref_format(runner, &full_ref)?;
    verify_cache_integrity(cache_dir, shared_group)?;

    sanitize_worktree_links(cache_dir, ".git", worktree_dir)?;
    let source = worktree_dir.join(".git");
    let head_oid = runner
        .run_checked(
            Some(&source),
            None,
            AllowedProtocol::None,
            &GitCredential::None,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{full_ref}^{{commit}}"),
            ],
        )?
        .trim()
        .to_owned();

    import_workspace_commit(runner, cache_dir, worktree_dir, &head_oid)?;
    // Verify head descends from recorded base_commit (`doc-35` §Pushing step 3).
    let anc = runner.run(
        Some(cache_dir),
        None,
        AllowedProtocol::None,
        &GitCredential::None,
        &["merge-base", "--is-ancestor", base_commit, &head_oid],
    )?;
    if anc.status != 0 {
        return Err(GitError::Conflict(format!(
            "branch `{branch}` head `{head_oid}` does not descend from recorded base `{base_commit}`"
        )));
    }

    // Push by commit ID, never `+`, never `--force` (`doc-35` §Pushing step 4).
    let refspec = format!("{head_oid}:refs/heads/{branch}");
    let out = runner.run(
        Some(cache_dir),
        None,
        remote.protocol,
        &remote.credential,
        &["push", "--", &remote.url, &refspec],
    )?;
    if out.status != 0 {
        let stderr = out.stderr.trim().to_owned();
        if stderr.contains("non-fast-forward") || stderr.contains("rejected") {
            return Err(GitError::Conflict(format!(
                "non-fast-forward push rejected: {stderr}"
            )));
        }
        return Err(GitError::RemoteUnavailable(stderr));
    }

    // Record pushed head under `refs/remotes/origin/<branch>`.
    runner.run_checked(
        Some(cache_dir),
        None,
        AllowedProtocol::None,
        &GitCredential::None,
        &[
            "update-ref",
            &format!("refs/remotes/origin/{branch}"),
            &head_oid,
        ],
    )?;

    crate::tracking::publish(runner, cache_dir)?;
    Ok(PushResult {
        branch: branch.to_owned(),
        commit: head_oid,
    })
}

fn verify_cleanup_head_and_status(
    runner: &GitRunner,
    cache_dir: &Path,
    worktree_dir: &Path,
    admin_dir_name: &str,
    branch: &str,
    integration_branch: &str,
) -> Result<(String, bool, bool), GitError> {
    let status_out = runner.run_checked(
        Some(&worktree_dir.join(admin_dir_name)),
        Some(worktree_dir),
        AllowedProtocol::None,
        &GitCredential::None,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--ignore-submodules=dirty",
        ],
    )?;
    if !status_out.trim().is_empty() {
        return Err(GitError::Conflict(
            "worktree has uncommitted changes; refusing cleanup".into(),
        ));
    }

    let git_dir = worktree_dir.join(admin_dir_name);
    let head_oid = runner
        .run_checked(
            Some(&git_dir),
            Some(worktree_dir),
            AllowedProtocol::None,
            &GitCredential::None,
            &[
                "rev-parse",
                "--verify",
                &format!("refs/heads/{branch}^{{commit}}"),
            ],
        )?
        .trim()
        .to_owned();
    let wt_head = runner
        .run_checked(
            Some(&git_dir),
            Some(worktree_dir),
            AllowedProtocol::None,
            &GitCredential::None,
            &["rev-parse", "--verify", "HEAD^{commit}"],
        )?
        .trim()
        .to_owned();
    if wt_head != head_oid {
        return Err(GitError::Conflict(
            "worktree HEAD does not match recorded task branch; refusing cleanup".into(),
        ));
    }

    let is_ancestor = |target_ref: &str| -> Result<bool, GitError> {
        Ok(runner
            .run(
                Some(cache_dir),
                None,
                AllowedProtocol::None,
                &GitCredential::None,
                &["merge-base", "--is-ancestor", &head_oid, target_ref],
            )?
            .status
            == 0)
    };
    let is_merged = is_ancestor(&format!("refs/remotes/origin/{integration_branch}"))?;
    let on_remote = is_ancestor(&format!("refs/remotes/origin/{branch}"))?;
    if !is_merged && !on_remote {
        return Err(GitError::Conflict(
            "worktree has unpushed commits not on remote or integration branch; refusing cleanup"
                .into(),
        ));
    }
    Ok((head_oid, is_merged, on_remote))
}

fn directory_has_entries(path: &Path) -> Result<bool, GitError> {
    match fs::read_dir(path) {
        Ok(mut entries) => entries
            .next()
            .transpose()
            .map(|entry| entry.is_some())
            .map_err(|e| GitError::io(path, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(GitError::io(path, e)),
    }
}

/// Inspect gitlink directories from the parent index without entering nested repositories.
fn verify_cleanup_submodules(
    runner: &GitRunner,
    git_dir: &Path,
    worktree: &Path,
) -> Result<(), GitError> {
    let entries = runner.run_checked(
        Some(git_dir),
        Some(worktree),
        AllowedProtocol::None,
        &GitCredential::None,
        &["ls-files", "-z", "--stage"],
    )?;
    for entry in entries.split('\0').filter(|entry| !entry.is_empty()) {
        let Some((meta, name)) = entry.split_once('\t') else {
            return Err(GitError::Conflict(
                "cannot verify submodule path before cleanup".into(),
            ));
        };
        if !meta.starts_with("160000 ") {
            continue;
        }
        // The text runner replaces invalid UTF-8. Never inspect a guessed path before deletion.
        if name.contains(char::REPLACEMENT_CHARACTER) {
            return Err(GitError::Conflict(
                "cannot verify submodule path before cleanup".into(),
            ));
        }
        if directory_has_entries(&worktree.join(name))? {
            return Err(GitError::Conflict(format!(
                "preserve populated submodule {name} before cleanup"
            )));
        }
    }
    if directory_has_entries(&git_dir.join("modules"))? {
        return Err(GitError::Conflict(
            "preserve local submodule repositories before cleanup".into(),
        ));
    }
    Ok(())
}

/// Keep the clone when removing it would discard an unpublished local ref.
fn verify_cleanup_refs(
    runner: &GitRunner,
    git_dir: &Path,
    remote: &RemoteSpec,
    branch: &str,
    approved_head: &str,
) -> Result<(), GitError> {
    let local = runner.run_checked(
        Some(git_dir),
        None,
        AllowedProtocol::None,
        &GitCredential::None,
        &["for-each-ref", "--format=%(objectname)%09%(refname)"],
    )?;
    if local.lines().any(|line| line.ends_with("\trefs/stash")) {
        return Err(GitError::Conflict(
            "preserve or clear the local stash before cleanup".into(),
        ));
    }
    // Cleanup archives the approved task tip itself. Every other ref needs a durable copy.
    let task_tip = format!("{approved_head}\trefs/heads/{branch}");
    let mut remaining: BTreeSet<_> = local
        .lines()
        .filter(|line| {
            *line != task_tip
                && !line
                    .split_once('\t')
                    .is_some_and(|(_, name)| crate::tracking::is_shared_ref(name))
        })
        .collect();
    if remaining.is_empty() {
        return Ok(());
    }
    let published = runner.run_checked(
        None,
        None,
        remote.protocol,
        &remote.credential,
        &["ls-remote", "--refs", "--", &remote.url],
    )?;
    for line in published.lines() {
        remaining.remove(line);
    }
    if remaining.is_empty() {
        return Ok(());
    }
    Err(GitError::Conflict(format!(
        "archive these local refs before cleanup: {}",
        remaining.into_iter().collect::<Vec<_>>().join(", ")
    )))
}

/// Computes recursive file sizes inside `root` without following symlinks (including `root`
/// itself, after stripping any trailing path separators), so symlink loops or escapes outside the
/// worktree can never hang or misreport disk usage.
pub(crate) fn dir_size_bytes(root: &Path) -> u64 {
    let normalized: PathBuf = root.components().collect();
    let Ok(root_meta) = fs::symlink_metadata(&normalized) else {
        return 0;
    };
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![normalized];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let ty = meta.file_type();
            if ty.is_symlink() {
                continue;
            }
            if ty.is_dir() {
                stack.push(path);
            } else if ty.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn validate_cleanup_worktree_dir(worktree_dir: &Path) -> Result<PathBuf, GitError> {
    if worktree_dir
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(GitError::SecurityViolation(
            "worktree path must not contain traversal components".into(),
        ));
    }
    let normalized: PathBuf = worktree_dir.components().collect();
    if normalized.as_os_str().is_empty() {
        return Err(GitError::SecurityViolation("worktree path is empty".into()));
    }
    let meta = fs::symlink_metadata(&normalized).map_err(|e| GitError::io(&normalized, e))?;
    if meta.file_type().is_symlink() {
        return Err(GitError::SecurityViolation(
            "refusing cleanup on symbolic link worktree path".into(),
        ));
    }
    if !meta.file_type().is_dir() {
        return Err(GitError::SecurityViolation(
            "worktree path is not a directory".into(),
        ));
    }
    Ok(normalized)
}

/// Cleans up a closed task's worktree after confirming zero uncommitted changes and zero unpushed
/// commits, pushing a `merged/<branch>` or `archive/<branch>` tag and compare-and-swap deleting
/// remote and local refs (`doc-35` §When a task is done, `TASK-333.85`).
#[expect(
    clippy::too_many_arguments,
    reason = "public worktree cleanup API takes explicit runner, paths, remote, branches, and cleanup options"
)]
pub fn cleanup_worktree(
    runner: &GitRunner,
    cache_dir: &Path,
    worktree_dir: &Path,
    admin_dir_name: &str,
    remote: &RemoteSpec,
    branch: &str,
    integration_branch: &str,
    options: CleanupOptions<'_>,
) -> Result<CleanupOutcome, GitError> {
    if !branch.starts_with("task/") {
        return Err(GitError::SecurityViolation(
            "cleanup only operates on `task/*` branches".into(),
        ));
    }
    if integration_branch.is_empty() || integration_branch.starts_with('-') {
        return Err(GitError::InvalidInput("invalid integration branch".into()));
    }
    check_ref_format(runner, &format!("refs/heads/{branch}"))?;
    check_ref_format(runner, &format!("refs/remotes/origin/{integration_branch}"))?;
    let worktree_dir = validate_cleanup_worktree_dir(worktree_dir)?;
    fetch_cache(runner, cache_dir, remote, options.shared_group)?;
    sanitize_worktree_links(cache_dir, admin_dir_name, &worktree_dir)?;
    let (head_oid, is_merged, on_remote) = verify_cleanup_head_and_status(
        runner,
        cache_dir,
        &worktree_dir,
        admin_dir_name,
        branch,
        integration_branch,
    )?;

    if let Some(approved_head) = options.approved_head {
        if head_oid != approved_head {
            return Err(GitError::Conflict(
                "worktree HEAD differs from the approved commit".into(),
            ));
        }
    }

    verify_cleanup_submodules(runner, &worktree_dir.join(admin_dir_name), &worktree_dir)?;
    let registrations = worktree_dir.join(admin_dir_name).join("worktrees");
    if directory_has_entries(&registrations)? {
        return Err(GitError::Conflict(
            "remove registered secondary worktrees before cleanup".into(),
        ));
    }

    verify_cleanup_refs(
        runner,
        &worktree_dir.join(admin_dir_name),
        remote,
        branch,
        &head_oid,
    )?;

    let unpushed_empty_branch =
        !on_remote && is_merged && options.base_commit.is_some_and(|base| base == head_oid);
    let tag_name = if unpushed_empty_branch {
        String::new()
    } else {
        let name = if is_merged {
            format!("merged/{branch}")
        } else {
            format!("archive/{branch}")
        };
        let tag_ref = format!("refs/tags/{name}");
        runner.run_checked(
            Some(cache_dir),
            None,
            AllowedProtocol::None,
            &GitCredential::None,
            &["update-ref", &tag_ref, &head_oid],
        )?;
        runner.run_checked(
            Some(cache_dir),
            None,
            remote.protocol,
            &remote.credential,
            &["push", "--", &remote.url, &format!("{tag_ref}:{tag_ref}")],
        )?;
        name
    };

    if on_remote {
        let lease = format!("--force-with-lease=refs/heads/{branch}:{head_oid}");
        let del_spec = format!(":refs/heads/{branch}");
        runner.run_checked(
            Some(cache_dir),
            None,
            remote.protocol,
            &remote.credential,
            &["push", &lease, "--", &remote.url, &del_spec],
        )?;
    }

    let freed_bytes = dir_size_bytes(&worktree_dir);
    fs::remove_dir_all(&worktree_dir).map_err(|e| GitError::io(&worktree_dir, e))?;
    let cache_head_ref = format!("refs/heads/{branch}");
    let existing_cache_head = runner.run(
        Some(cache_dir),
        None,
        AllowedProtocol::None,
        &GitCredential::None,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{cache_head_ref}^{{commit}}"),
        ],
    )?;
    if existing_cache_head.status == 0 {
        let existing_oid = existing_cache_head.stdout.trim();
        runner.run_checked(
            Some(cache_dir),
            None,
            AllowedProtocol::None,
            &GitCredential::None,
            &["update-ref", "-d", &cache_head_ref, existing_oid],
        )?;
    }

    Ok(CleanupOutcome {
        tag_name,
        head_commit: head_oid,
        merged: is_merged,
        freed_bytes,
    })
}

/// Creates a Git checkpoint bundle (`durable/checkpoints/<task>/<repo>/...`) before cache
/// deletion or cross-office handoff (`doc-35` Open Question #9).
pub fn create_checkpoint_bundle(
    runner: &GitRunner,
    paths: (&Path, &Path),
    bundle_path: &Path,
    branch: &str,
    shared_group: bool,
) -> Result<(), GitError> {
    let (cache_dir, worktree_dir) = paths;
    if !branch.starts_with("task/") {
        return Err(GitError::SecurityViolation(
            "checkpoint bundle only operates on `task/*` branches".into(),
        ));
    }
    check_ref_format(runner, &format!("refs/heads/{branch}"))?;
    verify_cache_integrity(cache_dir, shared_group)?;
    sanitize_worktree_links(cache_dir, ".git", worktree_dir)?;
    let out_str = bundle_path
        .to_str()
        .ok_or_else(|| GitError::InvalidInput("bundle path not UTF-8".into()))?;
    if out_str.is_empty() || out_str.starts_with('-') {
        return Err(GitError::InvalidInput(
            "bundle path must be non-empty and must not start with `-`".into(),
        ));
    }
    if let Some(parent) = bundle_path.parent() {
        crate::create_git_dirs(parent, shared_group)?;
    }
    let git_dir = worktree_dir.join(".git");
    runner.run_checked(
        Some(&git_dir),
        None,
        AllowedProtocol::None,
        &GitCredential::None,
        &["bundle", "create", out_str, &format!("refs/heads/{branch}")],
    )?;
    Ok(())
}

/// Derives the exact sandbox writable roots and fixed write denies for a task session worktree
/// (`doc-35` §Sandbox and deny rules for the selected paths, `FC-103`).
pub fn derive_sandbox_rules(
    cache_dir: &Path,
    _admin_dir_name: &str,
    worktree_dir: &Path,
) -> SandboxRules {
    let git = worktree_dir.join(".git");
    let mut fixed_write_denies = vec![cache_dir.to_path_buf()];
    fixed_write_denies.extend(
        [
            "config",
            "config.worktree",
            "hooks",
            "info",
            "objects/info",
            "refs/replace",
            "commondir",
            "shallow",
        ]
        .map(|name| git.join(name)),
    );
    fixed_write_denies.extend(
        org_platform::confinement::fixed_git_path_dirs()
            .iter()
            .map(PathBuf::from),
    );
    SandboxRules {
        writable_roots: vec![worktree_dir.to_path_buf()],
        fixed_write_denies,
        readable_cache: cache_dir.to_path_buf(),
    }
}
