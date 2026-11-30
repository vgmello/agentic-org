//! The HQ end of the typed task-comment lane, tied to the peer registry and server lifetime.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use org_office::Office;
use org_proto::tasks::{TaskCommentReceipt, TasksCommentParams};
use org_proto::{ApiError, ErrorCode, Outcome};
use org_sync_proto::frame::{ForwardedTaskComment, ForwardedTaskCommentReply};
use org_sync_proto::{encode_sync_frame, SyncFrame};

use super::super::task_comments::{unavailable, unknown_outcome, COMMENT_BUDGET};
use super::super::{MAX_INFLIGHT_PROXIED_RPCS, MAX_SATELLITE_RPC_WORKERS};
use super::HqPeerHandle;
use crate::link::hq_peer::HqSessionPeer;

pub type TaskCommentHandler = Arc<
    dyn Fn(
            &str,
            &str,
            TasksCommentParams,
            Instant,
            Arc<AtomicBool>,
        ) -> Result<TaskCommentReceipt, ApiError>
        + Send
        + Sync,
>;

#[derive(Default)]
struct Attempts {
    active: HashSet<String>,
    replies: VecDeque<ForwardedTaskCommentReply>,
}

#[derive(Default)]
pub(super) struct CommentSession(Mutex<Attempts>);

impl CommentSession {
    fn reserve(&self, id: &str) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        state.active.len() < MAX_INFLIGHT_PROXIED_RPCS && state.active.insert(id.to_owned())
    }
}

#[derive(Default)]
pub(crate) struct HqTaskComments {
    handler: OnceLock<(Weak<Office>, TaskCommentHandler)>,
    stopping: Arc<AtomicBool>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl HqTaskComments {
    pub(crate) fn install(&self, office: &Arc<Office>, handler: TaskCommentHandler) {
        let _ = self.handler.set((Arc::downgrade(office), handler));
    }

    pub(crate) fn available(&self) -> bool {
        self.handler.get().is_some()
    }

    pub(crate) fn begin_shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    pub(crate) fn wait_for_workers(&self) {
        let workers = std::mem::take(&mut *self.workers.lock().unwrap_or_else(|p| p.into_inner()));
        for worker in workers {
            let _ = worker.join();
        }
    }

    /// Reserves each attempt until the stream drains its reply. A duplicate or full lane ends
    /// the offending session so one attempt cannot acquire two writer jobs or two outcomes.
    pub(crate) fn receive(
        &self,
        peer: &HqSessionPeer<'_>,
        handle: &Arc<HqPeerHandle>,
        comment: ForwardedTaskComment,
    ) -> bool {
        let deadline =
            Instant::now() + Duration::from_millis(comment.remaining_ms).min(COMMENT_BUDGET);
        if !handle.is_persistent()
            || !org_proto::is_uuid_v7(&comment.attempt_id)
            || !handle.comments.reserve(&comment.attempt_id)
        {
            return false;
        }
        let attempt_id = comment.attempt_id.clone();
        if let Err(error) = self.start_worker(peer, handle, comment, deadline) {
            handle.reply_to_comment(attempt_id, Err(error));
        }
        true
    }

    fn start_worker(
        &self,
        peer: &HqSessionPeer<'_>,
        handle: &Arc<HqPeerHandle>,
        comment: ForwardedTaskComment,
        deadline: Instant,
    ) -> Result<(), ApiError> {
        let Some((office, handler)) = self.handler.get() else {
            return Err(unavailable("HQ task-comment forwarding is unavailable"));
        };
        if Instant::now() >= deadline {
            return Err(unavailable("task comment expired before HQ admission"));
        }
        let mut workers = self.workers.lock().unwrap_or_else(|p| p.into_inner());
        workers.retain(|worker| !worker.is_finished());
        if self.stopping.load(Ordering::Acquire) || workers.len() >= MAX_SATELLITE_RPC_WORKERS {
            return Err(unavailable("HQ task-comment workers are busy or stopping"));
        }
        let office = office.clone();
        let handler = Arc::clone(handler);
        let stopping = Arc::clone(&self.stopping);
        let reply_handle = Arc::downgrade(handle);
        let origin = peer.sat_id.as_str().to_owned();
        let cert = peer.cert_serial_hex.to_owned();
        let worker = thread::Builder::new()
            .name("hq-task-comment".into())
            .spawn(move || {
                let Some(office) = office.upgrade() else {
                    return;
                };
                let result = org_office::run_if_peer_active(&office, &origin, Some(&cert), || {
                    if stopping.load(Ordering::Acquire) {
                        return Err(unavailable("HQ is stopping"));
                    }
                    handler(
                        &origin,
                        &comment.employee_id,
                        TasksCommentParams {
                            command_id: comment.command_id,
                            task: comment.task_id,
                            comment_id: comment.comment_id,
                            body_markdown: comment.body_markdown,
                            attachment_ids: Vec::new(),
                        },
                        deadline,
                        stopping,
                    )
                });
                if let Some(handle) = reply_handle.upgrade() {
                    let result = match result {
                        Ok(Some(result)) => result,
                        Ok(None) => Err(ApiError::new(
                            ErrorCode::NotAuthorized,
                            "origin office is no longer authorized",
                        )),
                        Err(_) => Err(unavailable("HQ could not verify the origin office")),
                    };
                    handle.reply_to_comment(comment.attempt_id, result);
                }
            })
            .map_err(|_| unavailable("HQ could not start a task-comment worker"))?;
        workers.push(worker);
        Ok(())
    }
}

impl HqPeerHandle {
    pub(crate) fn take_comment_replies(&self) -> VecDeque<SyncFrame> {
        let mut state = self.comments.0.lock().unwrap_or_else(|p| p.into_inner());
        std::mem::take(&mut state.replies)
            .into_iter()
            .map(|reply| {
                state.active.remove(&reply.attempt_id);
                SyncFrame::TaskCommentReply { reply }
            })
            .collect()
    }

    fn reply_to_comment(&self, attempt_id: String, result: Result<TaskCommentReceipt, ApiError>) {
        let outcome = match result {
            Ok(comment) => match serde_json::to_value(comment) {
                Ok(value) => Outcome::Result(value),
                Err(_) => Outcome::Error(unknown_outcome()),
            },
            Err(error) => Outcome::Error(error),
        };
        let mut reply = ForwardedTaskCommentReply {
            attempt_id,
            outcome: serde_json::to_value(outcome).unwrap_or_else(|_| unknown_outcome_value()),
        };
        if encode_sync_frame(&SyncFrame::TaskCommentReply {
            reply: reply.clone(),
        })
        .is_err()
        {
            reply.outcome = unknown_outcome_value();
        }
        self.comments
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replies
            .push_back(reply);
        self.notify_wake();
    }
}

fn unknown_outcome_value() -> serde_json::Value {
    serde_json::json!({"error": {"code": "timeout", "message": "HQ may have accepted the task comment"}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_maximum_plain_comment_fits_the_bounded_receipt() {
        use org_proto::tasks::{TaskCommentTaskReference, TaskCommentWire, TASK_COMMENT_MAX_CHARS};

        let handle = HqPeerHandle::new().unwrap();
        let receipt = TaskCommentReceipt {
            task: TaskCommentTaskReference {
                id: "0193a5c0-0000-7000-8000-000000000051".into(),
                key: "T-A1".into(),
                revision: 2,
            },
            comment: TaskCommentWire {
                id: "0193a5c0-0000-7000-8000-000000000052".into(),
                position: 0,
                author_id: "0193a5c0-0000-7000-8000-000000000053".into(),
                created_at: "2026-11-30T00:00:00.000Z".into(),
                body_markdown: "\u{1}".repeat(TASK_COMMENT_MAX_CHARS),
                attachments: Vec::new(),
            },
        };
        assert!(handle.comments.reserve("one"));
        handle.reply_to_comment("one".into(), Ok(receipt.clone()));
        let mut frames = handle.take_comment_replies();
        let frame = frames.pop_front().unwrap();
        assert!(encode_sync_frame(&frame).unwrap().len() < 100 * 1024);
        let SyncFrame::TaskCommentReply { reply } = frame else {
            panic!("expected the task comment acknowledgement");
        };
        let Outcome::Result(value) = serde_json::from_value(reply.outcome).unwrap() else {
            panic!("expected a receipt");
        };
        assert_eq!(
            serde_json::from_value::<TaskCommentReceipt>(value).unwrap(),
            receipt
        );
    }

    #[test]
    fn one_peer_attempt_has_one_slot_until_the_reply_is_drained() {
        let handle = HqPeerHandle::new().unwrap();
        assert!(handle.comments.reserve("one"));
        assert!(!handle.comments.reserve("one"));
        handle.reply_to_comment("one".into(), Err(unavailable("fixture")));
        assert!(!handle.comments.reserve("one"));
        assert_eq!(handle.take_comment_replies().len(), 1);
        assert!(handle.comments.reserve("one"));
    }
}
