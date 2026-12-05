//! Post-closure task worktree cleanup sweeper (`doc-35` §When a task is done, `TASK-333.85`).
//!
//! Removes active worktrees belonging to `done` or `cancelled` tasks once verified clean and
//! preserved on the remote (merged into the integration branch or pushed to the task branch),
//! reclaiming ignored build outputs (`target/`, `node_modules/`) and reporting freed space.
//! Never deletes a worktree with uncommitted changes, unpushed commits, or an active agent turn.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use org_git::{cleanup_worktree, remote_default_branch, CleanupOptions, GitError};
use org_office::git::{bare_cache_path, TaskWorkspaceRecord};
use org_proto::tasks::TaskStatus;

use super::credentials::resolve_remote_spec;
use super::redaction::{redact_git_error_for_log, scrub_git_log_text};
use super::GitService;

/// Periodic background sweep interval (well inside `TASK-333.85` AC #1's 1-hour ceiling).
pub(crate) const DEFAULT_WORKTREE_CLEANUP_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// Summary of one closed-task worktree cleanup sweep.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct WorktreeCleanupReport {
    pub cleaned: usize,
    pub already_absent: usize,
    pub skipped_open: usize,
    pub skipped_in_use: usize,
    pub skipped_dirty: usize,
    pub skipped_unpushed: usize,
    pub skipped_error: usize,
    pub freed_bytes: u64,
}

pub(super) enum WorktreePathState {
    PresentDir(PathBuf),
    Absent,
    InvalidOrError(String),
}

enum LockedCleanupResult {
    Cleaned(org_git::CleanupOutcome),
    Absent,
    SkippedReopened,
    SkippedInUse,
}

fn has_traversal_or_dot(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
}

/// Inspects a worktree path without following symlinks (stripping trailing slashes first) and
/// fails closed on traversal components, symlinks, non-directories, and non-`NotFound` I/O errors.
pub(super) fn inspect_worktree_path(wt_path: &Path) -> WorktreePathState {
    if has_traversal_or_dot(wt_path) {
        return WorktreePathState::InvalidOrError(
            "worktree path contains traversal component".into(),
        );
    }
    let normalized: PathBuf = wt_path.components().collect();
    if normalized.as_os_str().is_empty() {
        return WorktreePathState::InvalidOrError("worktree path is empty".into());
    }
    match std::fs::symlink_metadata(&normalized) {
        Ok(meta) if meta.file_type().is_symlink() => {
            WorktreePathState::InvalidOrError("worktree path is a symbolic link".into())
        }
        Ok(meta) if meta.file_type().is_dir() => WorktreePathState::PresentDir(normalized),
        Ok(_) => WorktreePathState::InvalidOrError("worktree path is not a directory".into()),
        Err(err) if err.kind() == ErrorKind::NotFound => WorktreePathState::Absent,
        Err(err) => WorktreePathState::InvalidOrError(format!("cannot stat worktree path: {err}")),
    }
}

impl GitService {
    /// Wakes the background worktree cleanup loop (called after a task transitions to `done` or
    /// `cancelled`, after `review.merge`, and on office shutdown). Non-blocking.
    pub(crate) fn notify_cleanup_needed(&self) {
        let (lock, cvar) = &*self.cleanup_wake;
        let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
        *pending = true;
        cvar.notify_all();
    }

    /// Scans all active task workspaces recorded in this office and cleans up every closed
    /// (`done` or `cancelled`) task's worktree that has no uncommitted work, no unpushed commits,
    /// and no running agent session.
    #[cfg(test)]
    pub(crate) fn sweep_closed_task_worktrees(&self) -> WorktreeCleanupReport {
        self.sweep_closed_task_worktrees_until(None)
    }

    pub(crate) fn sweep_closed_task_worktrees_until(
        &self,
        stop: Option<&AtomicBool>,
    ) -> WorktreeCleanupReport {
        // Never touch workspaces on a satellite before its initial HQ snapshot is installed.
        if self
            .office
            .sync_status()
            .is_ok_and(|s| s.initial_snapshot_required)
        {
            return WorktreeCleanupReport::default();
        }
        let active: Vec<(String, TaskWorkspaceRecord)> = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .workspaces
                .iter()
                .filter(|(_, w)| w.state == "active")
                .map(|(k, w)| (k.clone(), w.clone()))
                .collect()
        };
        let mut report = WorktreeCleanupReport::default();
        if active.is_empty() {
            return report;
        }
        let owner = self.office.effective_owner_member_id();
        for (ws_key, ws) in active {
            if stop.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                break;
            }
            self.sweep_one_workspace(&owner, &ws_key, &ws, &mut report);
        }
        if report.cleaned > 0 {
            eprintln!(
                "agentic-org-office: worktree cleanup removed {} closed task worktree(s), freed {}",
                report.cleaned,
                format_bytes(report.freed_bytes),
            );
        }
        report
    }

    fn sweep_one_workspace(
        &self,
        owner: &str,
        ws_key: &str,
        ws: &TaskWorkspaceRecord,
        report: &mut WorktreeCleanupReport,
    ) {
        let ctx = match self.office.task_git_context(owner, &ws.task_id) {
            Ok(Ok(ctx)) => ctx,
            Ok(Err(err)) => {
                self.log_skip_once(ws_key, "context", || {
                    format!(
                        "skipping worktree cleanup for task {} ({}): {}",
                        ws.task_key,
                        ws.branch,
                        scrub_git_log_text(&err.message)
                    )
                });
                report.skipped_error += 1;
                return;
            }
            Err(err) => {
                self.log_skip_once(ws_key, "context_io", || {
                    format!(
                        "skipping worktree cleanup for task {} ({}): {}",
                        ws.task_key,
                        ws.branch,
                        scrub_git_log_text(&err.to_string())
                    )
                });
                report.skipped_error += 1;
                return;
            }
        };
        if !matches!(ctx.task.status, TaskStatus::Done | TaskStatus::Cancelled) {
            report.skipped_open += 1;
            return;
        }
        if self.employee_has_active_turn(&ws.employee_id) {
            report.skipped_in_use += 1;
            return;
        }

        let wt_path = match inspect_worktree_path(Path::new(&ws.worktree_path)) {
            WorktreePathState::PresentDir(path) => path,
            WorktreePathState::Absent => {
                self.mark_workspace_cleaned(ws_key, &ws.branch);
                report.already_absent += 1;
                return;
            }
            WorktreePathState::InvalidOrError(reason) => {
                self.log_skip_once(ws_key, "path", || {
                    format!(
                        "refusing worktree cleanup for closed task {} ({}): {}",
                        ws.task_key,
                        ws.branch,
                        scrub_git_log_text(&reason)
                    )
                });
                report.skipped_error += 1;
                return;
            }
        };
        if ws.admin_dir_name.is_empty() {
            report.skipped_error += 1;
            return;
        }
        let Some(repo) = ctx
            .repositories
            .iter()
            .find(|r| r.id.as_str() == ws.repository_id)
        else {
            report.skipped_error += 1;
            return;
        };
        let remote = match resolve_remote_spec(&self.office, repo) {
            Ok(remote) => remote,
            Err(err) => {
                self.log_skip_once(ws_key, "remote", || {
                    format!(
                        "skipping worktree cleanup for closed task {} ({}): {}",
                        ws.task_key,
                        ws.branch,
                        scrub_git_log_text(&err.message)
                    )
                });
                report.skipped_error += 1;
                return;
            }
        };
        let runner = match self.runner() {
            Ok(runner) => runner,
            Err(_) => {
                report.skipped_error += 1;
                return;
            }
        };
        let bare = bare_cache_path(
            self.office.runtime_root(),
            &self.office.info().office_id,
            &repo.id,
        );
        let project_integration = ctx.project.as_ref().and_then(|p| {
            p.repositories
                .iter()
                .find(|l| l.repository_id == repo.id)
                .map(|l| l.integration_branch.clone())
        });

        let outcome = self.locks.with_lock(&bare, || {
            // Re-verify task closure and active-turn state inside the repo lock so a concurrent
            // reopen (`Done -> InProgress`) or newly started turn cannot race with deletion.
            match self.office.task_inspect(&ws.task_id) {
                Ok(Ok(inspected)) => {
                    if !matches!(
                        inspected.task.status,
                        TaskStatus::Done | TaskStatus::Cancelled
                    ) {
                        return Ok(LockedCleanupResult::SkippedReopened);
                    }
                }
                Ok(Err(err)) => return Err(GitError::Conflict(err.message)),
                Err(err) => return Err(GitError::Conflict(err.to_string())),
            }
            if self.employee_has_active_turn(&ws.employee_id) {
                return Ok(LockedCleanupResult::SkippedInUse);
            }
            let locked_path = match inspect_worktree_path(&wt_path) {
                WorktreePathState::PresentDir(p) => p,
                WorktreePathState::Absent => return Ok(LockedCleanupResult::Absent),
                WorktreePathState::InvalidOrError(reason) => {
                    return Err(GitError::SecurityViolation(reason));
                }
            };
            let integration = project_integration
                .clone()
                .or_else(|| remote_default_branch(&runner, &remote).ok().flatten())
                .unwrap_or_else(|| "main".to_owned());
            let base_commit = (!ws.base_commit.is_empty()).then_some(ws.base_commit.as_str());
            let cleaned = cleanup_worktree(
                &runner,
                &bare,
                &locked_path,
                &ws.admin_dir_name,
                &remote,
                &ws.branch,
                &integration,
                CleanupOptions {
                    approved_head: None,
                    base_commit,
                    shared_group: false,
                },
            )?;
            prune_empty_worktree_parents(
                &locked_path,
                &self
                    .office
                    .runtime_root()
                    .join(&self.office.info().office_id)
                    .join("teams"),
            );
            Ok(LockedCleanupResult::Cleaned(cleaned))
        });

        self.apply_cleanup_outcome(ws_key, ws, outcome, report);
    }

    fn apply_cleanup_outcome(
        &self,
        ws_key: &str,
        ws: &TaskWorkspaceRecord,
        outcome: Result<LockedCleanupResult, GitError>,
        report: &mut WorktreeCleanupReport,
    ) {
        match outcome {
            Ok(LockedCleanupResult::Cleaned(cleaned)) => {
                self.mark_workspace_cleaned(ws_key, &ws.branch);
                report.cleaned += 1;
                report.freed_bytes = report.freed_bytes.saturating_add(cleaned.freed_bytes);
                eprintln!(
                    "agentic-org-office: cleaned worktree for closed task {} ({}), freed {}",
                    ws.task_key,
                    ws.branch,
                    format_bytes(cleaned.freed_bytes),
                );
            }
            Ok(LockedCleanupResult::Absent) => {
                self.mark_workspace_cleaned(ws_key, &ws.branch);
                report.already_absent += 1;
            }
            Ok(LockedCleanupResult::SkippedReopened) => {
                report.skipped_open += 1;
            }
            Ok(LockedCleanupResult::SkippedInUse) => {
                report.skipped_in_use += 1;
            }
            Err(GitError::Conflict(msg)) if msg.contains("uncommitted") => {
                report.skipped_dirty += 1;
                self.log_skip_once(ws_key, "dirty", || {
                    format!(
                        "keeping worktree for closed task {} ({}): uncommitted work present; archive to a wip branch first",
                        ws.task_key, ws.branch
                    )
                });
            }
            Err(GitError::Conflict(msg)) if msg.contains("unpushed") => {
                report.skipped_unpushed += 1;
                self.log_skip_once(ws_key, "unpushed", || {
                    format!(
                        "keeping worktree for closed task {} ({}): unpushed commits not on remote or integration branch",
                        ws.task_key, ws.branch
                    )
                });
            }
            Err(err) => {
                report.skipped_error += 1;
                self.log_skip_once(ws_key, "error", || {
                    format!(
                        "worktree cleanup deferred for closed task {} ({}): {}",
                        ws.task_key,
                        ws.branch,
                        redact_git_error_for_log(&err)
                    )
                });
            }
        }
    }

    fn employee_has_active_turn(&self, employee_id: &str) -> bool {
        self.sessions()
            .is_some_and(|sessions| sessions.has_active_turn_or_lease(employee_id))
    }

    /// Compare-and-swap transitions `ws_key` from `"active"` to `"cleaned"` only when the stored
    /// entry still matches `expected_branch`, so a lagging cleanup cannot clobber a replacement
    /// workspace prepared after a concurrent task reopen (`TASK-333.85`).
    pub(super) fn mark_workspace_cleaned(&self, ws_key: &str, expected_branch: &str) {
        let updated = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let matched = match guard.workspaces.get_mut(ws_key) {
                Some(entry) if entry.state == "active" && entry.branch == expected_branch => {
                    entry.state = "cleaned".into();
                    true
                }
                _ => false,
            };
            if matched {
                if let Err(err) = self.save_state_locked(&guard) {
                    eprintln!(
                        "agentic-org-office: worktree cleanup state save failed: {}",
                        scrub_git_log_text(&err.message)
                    );
                }
            }
            matched
        };
        if updated {
            self.cleanup_skip_logged
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(ws_key);
        }
    }

    fn log_skip_once(&self, ws_key: &str, kind: &'static str, msg: impl FnOnce() -> String) {
        let mut logged = self
            .cleanup_skip_logged
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if logged.get(ws_key).copied() == Some(kind) {
            return;
        }
        logged.insert(ws_key.to_owned(), kind);
        drop(logged);
        eprintln!("agentic-org-office: {}", msg());
    }
}

fn is_real_non_symlink_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
}

/// Verifies `target` is strictly below `root` and every directory component from `root` down to
/// `target` (inclusive) is a real non-symlink directory, preventing intermediate symlink escapes.
fn all_real_non_symlink_dirs_under(root: &Path, target: &Path) -> bool {
    if !is_real_non_symlink_dir(root) {
        return false;
    }
    let Ok(rel) = target.strip_prefix(root) else {
        return false;
    };
    if rel.as_os_str().is_empty() {
        return false;
    }
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                cur.push(part);
                if !is_real_non_symlink_dir(&cur) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// Removes empty `repositories/` and `<task_id>/` parent folders left behind by a removed
/// worktree, strictly inside `teams_root`, rejecting traversal components and symlinks at every
/// path level.
pub(super) fn prune_empty_worktree_parents(wt_path: &Path, teams_root: &Path) {
    if has_traversal_or_dot(wt_path) || has_traversal_or_dot(teams_root) {
        return;
    }
    let normalized_wt: PathBuf = wt_path.components().collect();
    let normalized_root: PathBuf = teams_root.components().collect();
    let Some(repos_dir) = normalized_wt.parent() else {
        return;
    };
    if repos_dir.file_name() != Some(OsStr::new("repositories"))
        || !all_real_non_symlink_dirs_under(&normalized_root, repos_dir)
    {
        return;
    }
    if std::fs::remove_dir(repos_dir).is_ok() {
        if let Some(task_dir) = repos_dir.parent() {
            if all_real_non_symlink_dirs_under(&normalized_root, task_dir) {
                let _ = std::fs::remove_dir(task_dir);
            }
        }
    }
}

/// Formats a byte count for human-readable freed-space logs.
pub(crate) fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * 1024 * 1024;
    if bytes >= GIB {
        format!("{:.1} GiB ({bytes} bytes)", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB ({bytes} bytes)", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB ({bytes} bytes)", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} bytes")
    }
}

/// Spawns the background sweeper thread that cleans up closed-task worktrees both on demand
/// (when a task transitions to `done`/`cancelled` or merges) and periodically at `interval`.
pub(crate) fn spawn_worktree_cleanup_loop(
    git: Arc<GitService>,
    stop: Arc<AtomicBool>,
    interval: Duration,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("worktree-cleanup".into())
        .spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let _ = git.sweep_closed_task_worktrees_until(Some(&stop));
                let (lock, cvar) = &*git.cleanup_wake;
                let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
                if !*pending && !stop.load(Ordering::SeqCst) {
                    let (guard, _) = cvar
                        .wait_timeout(pending, interval)
                        .unwrap_or_else(|e| e.into_inner());
                    pending = guard;
                }
                *pending = false;
            }
        })
        .ok()
}
