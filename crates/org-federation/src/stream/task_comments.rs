//! The satellite end of the task-comment lane on the persistent office connection.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use org_proto::tasks::{TaskCommentReceipt, TasksCommentParams};
use org_proto::{ApiError, ErrorCode, Outcome};
use org_sync_proto::frame::{ForwardedTaskComment, ForwardedTaskCommentReply};
use org_sync_proto::{write_sync_frame_if, FrameCodecError, SyncFrame};

use super::{SatSyncWake, MAX_INFLIGHT_PROXIED_RPCS};

pub(super) const COMMENT_BUDGET: Duration = Duration::from_secs(5);
type ResultSender = mpsc::Sender<Result<TaskCommentReceipt, ApiError>>;

pub(super) fn unavailable(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::Unavailable, message)
}

pub(super) fn unknown_outcome() -> ApiError {
    ApiError::new(ErrorCode::Timeout, "HQ may have accepted the task comment")
}

struct Attempt {
    deadline: Instant,
    sender: ResultSender,
    started: Arc<AtomicBool>,
}

#[derive(Default)]
struct SatelliteCommentState {
    connected: bool,
    pending: VecDeque<ForwardedTaskComment>,
    replies: HashMap<String, Attempt>,
}

#[derive(Default)]
pub(super) struct SatelliteComments(Mutex<SatelliteCommentState>);

pub(super) struct CommentConnection<'a> {
    comments: &'a SatelliteComments,
}

impl Drop for CommentConnection<'_> {
    fn drop(&mut self) {
        let mut state = self.comments.0.lock().unwrap_or_else(|p| p.into_inner());
        state.connected = false;
        state.pending.clear();
        for (_, attempt) in state.replies.drain() {
            let error = if attempt.started.load(Ordering::Acquire) {
                unknown_outcome()
            } else {
                unavailable("HQ disconnected before sending the task comment")
            };
            let _ = attempt.sender.send(Err(error));
        }
    }
}

impl SatelliteComments {
    pub(super) fn connect(&self) -> CommentConnection<'_> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).connected = true;
        CommentConnection { comments: self }
    }

    fn take_attempt(&self, id: &str) -> Option<Attempt> {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        state.pending.retain(|comment| comment.attempt_id != id);
        state.replies.remove(id)
    }

    fn begin_write(&self, id: &str) -> bool {
        let state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let Some(attempt) = state.replies.get(id) else {
            return false;
        };
        if Instant::now() >= attempt.deadline {
            return false;
        }
        attempt.started.store(true, Ordering::Release);
        true
    }

    pub(super) fn flush(&self, writer: &mut impl Write) -> Result<(), String> {
        let pending = std::mem::take(&mut self.0.lock().unwrap_or_else(|p| p.into_inner()).pending);
        for mut comment in pending {
            let id = comment.attempt_id.clone();
            let deadline = self
                .0
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .replies
                .get(&id)
                .map(|attempt| attempt.deadline);
            let Some(deadline) = deadline else { continue };
            comment.remaining_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            let result = if comment.remaining_ms == 0 {
                Ok(false)
            } else {
                write_sync_frame_if(writer, &SyncFrame::TaskCommentRequest { comment }, || {
                    self.begin_write(&id)
                })
            };
            let error = match result {
                Ok(true) => continue,
                Ok(false) => unavailable("task comment expired before sending to HQ"),
                Err(FrameCodecError::TooLarge(_)) => ApiError::new(
                    ErrorCode::InvalidRequest,
                    "task comment exceeds the federation frame size limit",
                ),
                Err(_) => return Err("failed writing task comment to HQ".into()),
            };
            if let Some(attempt) = self.take_attempt(&id) {
                let _ = attempt.sender.send(Err(error));
            }
        }
        Ok(())
    }

    pub(super) fn deliver(&self, reply: ForwardedTaskCommentReply) {
        let Some(attempt) = self.take_attempt(&reply.attempt_id) else {
            return;
        };
        if !attempt.started.load(Ordering::Acquire) {
            let _ = attempt.sender.send(Err(unavailable(
                "HQ reply arrived before sending the task comment",
            )));
            return;
        }
        if Instant::now() >= attempt.deadline {
            let _ = attempt.sender.send(Err(unknown_outcome()));
            return;
        }
        let result = match serde_json::from_value::<Outcome>(reply.outcome) {
            Ok(Outcome::Result(value)) => {
                serde_json::from_value(value).map_err(|_| unknown_outcome())
            }
            Ok(Outcome::Error(error)) => Err(error),
            Err(_) => Err(unknown_outcome()),
        };
        let _ = attempt.sender.send(result);
    }
}

impl SatSyncWake {
    /// Whether the current negotiated comment session is connected.
    #[cfg(feature = "testkit")]
    pub fn task_comment_session_connected(&self) -> bool {
        self.comments
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .connected
    }

    /// A caller bound to this local office submits one comment on the current HQ session.
    pub fn forward_task_comment(
        &self,
        attempt_id: String,
        employee_id: &str,
        params: TasksCommentParams,
    ) -> Result<TaskCommentReceipt, ApiError> {
        let deadline = Instant::now() + COMMENT_BUDGET;
        let (sender, receiver) = mpsc::channel();
        let started = Arc::new(AtomicBool::new(false));
        {
            let mut state = self.comments.0.lock().unwrap_or_else(|p| p.into_inner());
            if !state.connected {
                return Err(unavailable(
                    "HQ task-comment forwarding is unavailable on the current connection",
                ));
            }
            if state.replies.len() >= MAX_INFLIGHT_PROXIED_RPCS
                || state.replies.contains_key(&attempt_id)
            {
                return Err(unavailable(
                    "HQ task-comment queue is full or the attempt is already active",
                ));
            }
            state.replies.insert(
                attempt_id.clone(),
                Attempt {
                    deadline,
                    sender,
                    started: Arc::clone(&started),
                },
            );
            state.pending.push_back(ForwardedTaskComment {
                attempt_id: attempt_id.clone(),
                employee_id: employee_id.to_owned(),
                command_id: params.command_id,
                task_id: params.task,
                comment_id: params.comment_id,
                body_markdown: params.body_markdown,
                remaining_ms: 0,
            });
        }
        self.notify();
        receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| {
                self.comments.take_attempt(&attempt_id);
                Err(if started.load(Ordering::Acquire) {
                    unknown_outcome()
                } else {
                    unavailable("task comment expired before sending to HQ")
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued_comment(
        comments: &SatelliteComments,
        id: &str,
        deadline: Instant,
    ) -> mpsc::Receiver<Result<TaskCommentReceipt, ApiError>> {
        let (sender, receiver) = mpsc::channel();
        let mut state = comments.0.lock().unwrap();
        state.replies.insert(
            id.into(),
            Attempt {
                deadline,
                sender,
                started: Arc::new(AtomicBool::new(false)),
            },
        );
        state.pending.push_back(ForwardedTaskComment {
            attempt_id: id.into(),
            employee_id: "agent".into(),
            command_id: "command".into(),
            task_id: "task".into(),
            comment_id: "comment".into(),
            body_markdown: "Verification passed".into(),
            remaining_ms: 0,
        });
        receiver
    }

    #[test]
    fn expired_comment_emits_no_bytes() {
        let comments = SatelliteComments::default();
        let _connection = comments.connect();
        let reply = queued_comment(&comments, "expired", Instant::now());
        let mut wire = Vec::new();
        comments.flush(&mut wire).unwrap();
        assert!(wire.is_empty());
        assert_eq!(
            reply.try_recv().unwrap().unwrap_err().code,
            ErrorCode::Unavailable
        );
    }

    #[test]
    fn disconnect_discards_attempts_and_reports_if_the_write_may_have_started() {
        let comments = SatelliteComments::default();
        let connection = comments.connect();
        let deadline = Instant::now() + COMMENT_BUDGET;
        let sent = queued_comment(&comments, "sent", deadline);
        let mut wire = Vec::new();
        comments.flush(&mut wire).unwrap();
        assert!(!wire.is_empty());
        let unsent = queued_comment(&comments, "unsent", deadline);
        drop(connection);
        assert_eq!(
            sent.try_recv().unwrap().unwrap_err().code,
            ErrorCode::Timeout
        );
        assert_eq!(
            unsent.try_recv().unwrap().unwrap_err().code,
            ErrorCode::Unavailable
        );
        let _next_connection = comments.connect();
        wire.clear();
        comments.flush(&mut wire).unwrap();
        assert!(wire.is_empty());
    }
}
