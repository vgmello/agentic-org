//! Non-fatal post-commit effects for `tasks.*` writes (`TASK-333.26`).
//!
//! Once a task write commits in the office store, post-commit notifications, worktree
//! pre-preparation, and agent wakes must never turn the committed write into an RPC error or
//! block the caller's response past gateway deadlines. Worktree pre-preparation still runs
//! strictly before [`org_office_sessions::SessionManager::on_task_assigned_with_overrides`]
//! on the background worker so Turn 1 receives exact sandbox grants (`TASK-135` AC #4).

use std::sync::{mpsc, Arc, Mutex};

use org_office::organization_family::records::EmployeeKind;
use org_office::Office;

const POST_COMMIT_QUEUE_CAPACITY: usize = 256;

/// Payload for an asynchronous post-commit assignment wake + worktree pre-prepare.
pub(super) struct AssignedAgentWake {
    pub(super) actor: String,
    pub(super) agent_id: String,
    pub(super) task_id: String,
    pub(super) task_key: String,
    pub(super) task_title: String,
    pub(super) task_labels: Vec<String>,
}

enum PostCommitJob {
    AssignedAgent(AssignedAgentWake),
    #[cfg(test)]
    Flush(mpsc::SyncSender<()>),
}

struct PostCommitWorker {
    tx: mpsc::SyncSender<PostCommitJob>,
    handle: std::thread::JoinHandle<()>,
}

/// Lazily started bounded background worker for slow post-commit task assignment effects.
#[derive(Default)]
pub(super) struct PostCommitQueue {
    worker: Mutex<Option<PostCommitWorker>>,
}

impl PostCommitQueue {
    pub(super) fn enqueue_assigned_agent(
        &self,
        office: &Arc<Office>,
        git: Option<&Arc<crate::git_calls::GitService>>,
        sessions: Option<&Arc<org_office_sessions::SessionManager>>,
        wake: AssignedAgentWake,
    ) {
        if git.is_none() && sessions.is_none() {
            return;
        }
        let Some(tx) = self.sender_or_spawn(office, git, sessions) else {
            return;
        };
        let task_key = wake.task_key.clone();
        match tx.try_send(PostCommitJob::AssignedAgent(wake)) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                eprintln!(
                    "agentic-org-office: post-commit task wake queue full; skipping background wake for `{task_key}`"
                );
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                eprintln!(
                    "agentic-org-office: post-commit task wake worker disconnected for `{task_key}`"
                );
            }
        }
    }

    fn sender_or_spawn(
        &self,
        office: &Arc<Office>,
        git: Option<&Arc<crate::git_calls::GitService>>,
        sessions: Option<&Arc<org_office_sessions::SessionManager>>,
    ) -> Option<mpsc::SyncSender<PostCommitJob>> {
        let mut guard = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(worker) = guard.as_ref() {
            return Some(worker.tx.clone());
        }
        let (tx, rx) = mpsc::sync_channel::<PostCommitJob>(POST_COMMIT_QUEUE_CAPACITY);
        let worker_office = Arc::clone(office);
        let worker_git = git.cloned();
        let worker_sessions = sessions.cloned();
        let handle = match std::thread::Builder::new()
            .name("org-task-post-commit".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        PostCommitJob::AssignedAgent(wake) => {
                            run_nonfatal_hook("tasks.post_commit_wake", || {
                                run_assigned_agent_wake(
                                    &worker_office,
                                    worker_git.as_deref(),
                                    worker_sessions.as_deref(),
                                    wake,
                                );
                            });
                        }
                        #[cfg(test)]
                        PostCommitJob::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            }) {
            Ok(handle) => handle,
            Err(_) => {
                eprintln!(
                    "agentic-org-office: failed to spawn post-commit task wake worker thread"
                );
                return None;
            }
        };
        let sender = tx.clone();
        *guard = Some(PostCommitWorker { tx, handle });
        Some(sender)
    }

    #[cfg(test)]
    pub(super) fn flush(&self) {
        let tx = self
            .worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|w| w.tx.clone());
        let Some(tx) = tx else {
            return;
        };
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        if tx.send(PostCommitJob::Flush(done_tx)).is_ok() {
            let _ = done_rx.recv();
        }
    }
}

impl Drop for PostCommitQueue {
    fn drop(&mut self) {
        let worker = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(PostCommitWorker { tx, handle }) = worker {
            drop(tx);
            let _ = handle.join();
        }
    }
}

/// Runs a non-fatal post-commit hook so a panic after durable commit never turns an already
/// committed write into an RPC `StorageError` (HTTP 503). Logs only the static hook name.
pub(super) fn run_nonfatal_hook(hook: &'static str, f: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
        eprintln!(
            "agentic-org-office: non-fatal post-commit hook `{hook}` panicked after task write committed"
        );
    }
}

fn run_assigned_agent_wake(
    office: &Office,
    git: Option<&crate::git_calls::GitService>,
    sessions: Option<&org_office_sessions::SessionManager>,
    wake: AssignedAgentWake,
) {
    // Auto-pre-prepare any repository-linked task worktrees BEFORE waking Turn 1 so the
    // initial sandbox launch already holds exact doc-35 bare-cache grants (`TASK-135` AC #4).
    if let Some(git) = git {
        let _ = git.preprepare_task_worktrees_for_assignee(&wake.agent_id, &wake.task_id);
    }
    let Some(sessions) = sessions else {
        return;
    };
    let (actor_name, actor_is_person) = office
        .load_employee(&wake.actor)
        .ok()
        .flatten()
        .map(|e| (e.name, e.kind == EmployeeKind::Person))
        .unwrap_or_else(|| (wake.actor.clone(), false));
    let attachment_ids = office
        .attachment_list(
            &wake.agent_id,
            org_proto::attachments::AttachmentListParams {
                target_kind: Some(org_proto::attachments::AttachmentTargetKind::Task),
                target_id: Some(wake.task_id),
                scope: None,
                limit: Some(org_proto::attachments::ATTACHMENT_LIST_MAX_LIMIT),
                cursor: None,
            },
        )
        .ok()
        .and_then(Result::ok)
        .map(|res| {
            res.attachments
                .into_iter()
                .map(|att| att.id)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let turn_override =
        org_office_sessions::parse_task_routing_labels_or_default(&wake.task_labels);
    let _ = sessions.on_task_assigned_with_overrides(
        &wake.agent_id,
        &wake.actor,
        &actor_name,
        actor_is_person,
        &wake.task_key,
        &wake.task_title,
        attachment_ids,
        turn_override,
    );
}
