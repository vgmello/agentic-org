//! Post-closure task worktree cleanup sweeper (`doc-35` §When a task is done, `TASK-333.85`).
//!
//! Removes active worktrees belonging to `done` or `cancelled` tasks once verified clean and
//! preserved on the remote (merged into the integration branch or pushed to the task branch),
//! reclaiming ignored build outputs (`target/`, `node_modules/`) and reporting freed space.
//! Never deletes a worktree with uncommitted changes, unpushed commits, or an active agent turn.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use org_git::{cleanup_worktree, remote_default_branch, CleanupOptions, GitError};
use org_office::git::{bare_cache_path, TaskWorkspaceRecord};
use org_proto::directory::MemberPresence;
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

impl GitService {
    /// Wakes the background worktree cleanup loop (called after a task transitions to `done` or
    /// `cancelled`, and on office shutdown). Non-blocking; never runs Git I/O on RPC threads.
    pub(crate) fn notify_cleanup_needed(&self) {
        let (lock, cvar) = &*self.cleanup_wake;
        let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
        *pending = true;
        cvar.notify_all();
    }

    /// Scans all active task workspaces recorded in this office and cleans up every closed
    /// (`done` or `cancelled`) task's worktree that has no uncommitted work, no unpushed commits,
    /// and no running agent session.
    pub(crate) fn sweep_closed_task_worktrees(&self) -> WorktreeCleanupReport {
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
        let owner = self.office.owner_member_id();
        for (ws_key, ws) in active {
            self.sweep_one_workspace(owner, &ws_key, &ws, &mut report);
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
            Ok(Err(_)) | Err(_) => {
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

        let wt_path = Path::new(&ws.worktree_path);
        if !wt_path.exists() {
            self.mark_workspace_cleaned(ws_key);
            report.already_absent += 1;
            return;
        }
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
            if !wt_path.exists() {
                return Ok(None);
            }
            let integration = project_integration
                .clone()
                .or_else(|| remote_default_branch(&runner, &remote).ok().flatten())
                .unwrap_or_else(|| "main".to_owned());
            let base_commit = (!ws.base_commit.is_empty()).then_some(ws.base_commit.as_str());
            cleanup_worktree(
                &runner,
                &bare,
                wt_path,
                &ws.admin_dir_name,
                &remote,
                &ws.branch,
                &integration,
                CleanupOptions {
                    approved_head: None,
                    base_commit,
                    shared_group: false,
                },
            )
            .map(Some)
        });

        match outcome {
            Ok(Some(cleaned)) => {
                prune_empty_worktree_parents(
                    wt_path,
                    &self
                        .office
                        .runtime_root()
                        .join(&self.office.info().office_id)
                        .join("teams"),
                );
                self.mark_workspace_cleaned(ws_key);
                report.cleaned += 1;
                report.freed_bytes = report.freed_bytes.saturating_add(cleaned.freed_bytes);
                eprintln!(
                    "agentic-org-office: cleaned worktree for closed task {} ({}), freed {}",
                    ws.task_key,
                    ws.branch,
                    format_bytes(cleaned.freed_bytes),
                );
            }
            Ok(None) => {
                self.mark_workspace_cleaned(ws_key);
                report.already_absent += 1;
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
        let Some(sessions) = self.sessions() else {
            return false;
        };
        sessions
            .member_runtime_presence(employee_id)
            .is_some_and(|rt| {
                matches!(rt.presence, MemberPresence::Busy | MemberPresence::NeedsYou)
            })
    }

    fn mark_workspace_cleaned(&self, ws_key: &str) {
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.workspaces.get_mut(ws_key) {
                entry.state = "cleaned".into();
            }
            if let Err(err) = self.save_state_locked(&guard) {
                eprintln!(
                    "agentic-org-office: worktree cleanup state save failed: {}",
                    scrub_git_log_text(&err.message)
                );
            }
        }
        self.cleanup_skip_logged
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(ws_key);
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

/// Removes empty `repositories/` and `<task_id>/` parent folders left behind by a removed
/// worktree, strictly inside `teams_root` and never recursing or deleting non-empty directories.
fn prune_empty_worktree_parents(wt_path: &Path, teams_root: &Path) {
    let Some(repos_dir) = wt_path.parent() else {
        return;
    };
    if repos_dir.starts_with(teams_root) && repos_dir != teams_root {
        let _ = std::fs::remove_dir(repos_dir);
        if let Some(task_dir) = repos_dir.parent() {
            if task_dir.starts_with(teams_root) && task_dir != teams_root {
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
/// (when a task transitions to `done`/`cancelled`) and periodically at `interval`.
pub(crate) fn spawn_worktree_cleanup_loop(
    git: Arc<GitService>,
    stop: Arc<AtomicBool>,
    interval: Duration,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("worktree-cleanup".into())
        .spawn(move || {
            // Run one initial sweep shortly after startup so worktrees closed before a restart
            // are reclaimed without waiting a full interval.
            while !stop.load(Ordering::SeqCst) {
                let _ = git.sweep_closed_task_worktrees();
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
