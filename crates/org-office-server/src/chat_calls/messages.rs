//! Message chat calls: `chat.send` and its committed finish, `msg.reply`, `msg.accept`, and `msg.done`.

use crate::live::Live;
use org_proto::ask::{AskStatus, ChatAnswerParams};
use org_proto::chat::{
    header_only_received, ChatSend, ChatSendParams, ChatSendResult, DeliveredBecause, MsgAccept,
};
use org_proto::msg::{MsgSend, SendResult};
use org_proto::{ApiError, Call, ErrorCode, Request, Response};

use super::{invalid_params, ok_reply, storage_err, ChatService};

impl ChatService {
    fn finish_chat_send_committed(
        &self,
        member: &str,
        committed: &mut org_office::messaging::features::ChatSendCommitted,
    ) {
        if committed.inserted {
            let mut owner_touched = false;
            let is_plain_chat = org_proto::msg::is_plain_chat_kind(&committed.message.kind);
            let owner_urgent = committed.message.priority
                == org_proto::msg::MessagePriority::Urgent
                && member == self.office.effective_owner_member_id();
            for (header, (_, state)) in committed
                .delivered_headers()
                .into_iter()
                .zip(&committed.recipients)
            {
                let announcement = state.delivered_because == DeliveredBecause::Announcement;
                if !announcement || owner_urgent {
                    self.mailbox.notify_member(&header.to_member_id);
                }
                if header.to_member_id == self.owner_id && !is_plain_chat {
                    owner_touched = true;
                }
                self.live
                    .publish_live(Live::Received(Box::new(header_only_received(header))));
            }
            if owner_touched {
                self.live.record_mailbox_change();
            }
            self.watcher
                .on_channel_message_posted(&committed.message, committed.conversation_kind);
        }
        crate::federation::sync_native_message_relays(&self.office);
        self.notify_sat_sync();
        if let Some(sessions) = &self.sessions {
            let (woke, presence) = crate::wake_bridge::on_chat_send_committed(
                &self.office,
                sessions,
                member,
                committed,
            );
            committed.result.woke_agents = woke;
            committed.result.recipient_presence = presence;
        }
    }

    /// Sends as `chat.send` does: the HR guard, the commit, then wakes and live events.
    /// `Err(None)` is a storage failure (logged).
    fn send_now(
        &self,
        member: &str,
        params: ChatSendParams,
    ) -> Result<ChatSendResult, Option<ApiError>> {
        if !params.to.trim().starts_with('#') {
            match self.office.check_hr_message_allowed(member, &params.to) {
                Ok(Ok(())) => {}
                Ok(Err(refusal)) => return Err(Some(refusal)),
                Err(error) => {
                    crate::logged("chat.send.hr_guard", &error);
                    return Err(None);
                }
            }
        }
        match self.office.chat_send(member, params) {
            Ok(Ok(mut committed)) => {
                self.finish_chat_send_committed(member, &mut committed);
                Ok(committed.result)
            }
            Ok(Err(refusal)) => Err(Some(refusal)),
            Err(error) => {
                crate::logged("chat.send", &error);
                Err(None)
            }
        }
    }

    /// Sends an urgent office-originated system alert (`SenderKind::Office`, `OFFICE_SENDER`) to
    /// the organization lead (`effective_owner_member_id()`), surfacing in the lead's Inbox as a
    /// non-replyable Problem and relaying cleanly from satellite worker hosts to HQ (`TASK-333.86`).
    /// Returns `false` if deferred (e.g. satellite awaiting initial HQ snapshot) or storage fails.
    pub(crate) fn send_system_alert_to_owner(
        &self,
        kind: &str,
        subject: String,
        body: String,
    ) -> bool {
        if self
            .office
            .sync_status()
            .is_ok_and(|s| s.initial_snapshot_required)
        {
            return false;
        }
        let owner = self.office.effective_owner_member_id();
        if owner.is_empty() {
            return false;
        }
        match self.office.emit_office_notice(
            &owner,
            kind,
            org_proto::msg::MessagePriority::Urgent,
            subject,
            body,
        ) {
            Ok(Ok(committed)) => {
                if committed.inserted {
                    self.mailbox.notify_member(&owner);
                    if owner == self.owner_id {
                        self.live.record_mailbox_change();
                    }
                    self.live
                        .publish_live(Live::Received(Box::new(header_only_received(
                            committed.stored.message.header,
                        ))));
                }
                crate::federation::sync_native_message_relays(&self.office);
                self.notify_sat_sync();
                true
            }
            Ok(Err(_)) | Err(_) => false,
        }
    }

    pub(super) fn handle_chat_send(&self, member: &str, request: &Request) -> Response {
        let Ok(params) = request.params::<ChatSend>() else {
            return invalid_params(request.id, ChatSend::METHOD);
        };
        match self.send_now(member, params) {
            Ok(result) => ok_reply::<ChatSend>(request.id, &result),
            Err(Some(refusal)) => Response::error(request.id, refusal),
            Err(None) => storage_err(request.id),
        }
    }

    /// `msg.send` to another member or naming files (`TASK-98.2`, `TASK-333.90`): routed through
    /// `chat.send` so recipient wakes, file bindings, and cross-office relays run, then answered
    /// as `msg.send`.
    pub(super) fn handle_msg_send(&self, member: &str, request: &Request) -> Response {
        let Ok(params) = request.params::<MsgSend>() else {
            return invalid_params(request.id, MsgSend::METHOD);
        };
        let send = ChatSendParams {
            id: params.id,
            to: params.to,
            kind: params.kind,
            priority: params.priority,
            subject: params.subject,
            body: params.body,
            meta: params.meta,
            reply_to: params.reply_to,
            also_in_channel: false,
            reason: None,
            attachment_ids: params.attachment_ids,
        };
        match self.send_now(member, send) {
            Ok(result) => ok_reply::<MsgSend>(
                request.id,
                &SendResult {
                    id: result.id,
                    thread_id: result.thread_id,
                    local_seq: result.local_seq,
                    origin_seq: result.origin_seq,
                },
            ),
            Err(Some(refusal)) => Response::error(request.id, refusal),
            Err(None) => storage_err(request.id),
        }
    }

    pub(super) fn handle_msg_reply(&self, member: &str, request: &Request) -> Response {
        let Ok(params) = request.params::<org_proto::msg::MsgReply>() else {
            return invalid_params(request.id, org_proto::msg::MsgReply::METHOD);
        };
        if let Some(answered) = self.reply_as_answer(member, request.id, &params) {
            return answered;
        }
        match self.office.chat_reply(member, params) {
            Ok(Ok(mut committed)) => {
                if member == self.owner_id && committed.inserted {
                    self.live.record_mailbox_change();
                }
                self.finish_chat_send_committed(member, &mut committed);
                let reply = org_proto::msg::SendResult {
                    id: committed.result.id,
                    thread_id: committed.result.thread_id,
                    local_seq: committed.result.local_seq,
                    origin_seq: committed.result.origin_seq,
                };
                ok_reply::<org_proto::msg::MsgReply>(request.id, &reply)
            }
            Ok(Err(refusal)) => Response::error(request.id, refusal),
            Err(error) => {
                crate::logged("msg.reply", &error);
                storage_err(request.id)
            }
        }
    }

    /// A text reply to an open ask is that ask's answer (`TASK-333.46`), so a free-text required
    /// ask resolves and its asker wakes with the body. `None` keeps it a plain reply: the target
    /// is no open free-text ask, or the office refuses the body as its answer (an approval, another
    /// addressee, the asker itself), which `msg reply --answer` handles.
    /// An explicitly mirrored reply stays a normal threaded message.
    /// shortcut: a retry of an answering reply finds the ask closed and posts the body as a
    /// plain reply; key the answer by the reply's command id if retries show up.
    fn reply_as_answer(
        &self,
        member: &str,
        id: u64,
        params: &org_proto::msg::MsgReplyParams,
    ) -> Option<Response> {
        if params.also_in_channel || params.body.trim().is_empty() {
            return None;
        }
        let open = matches!(
            self.office.inspect_ask_status(member, &params.to_id),
            Ok(Ok(status)) if matches!(status.status, AskStatus::Waiting | AskStatus::RequiredPending)
        );
        if !open {
            return None;
        }
        let answer = ChatAnswerParams {
            ask_id: params.to_id.clone(),
            answers: Vec::new(),
            option_id: None,
            text: Some(params.body.clone()),
            attachment_ids: params.attachment_ids.clone(),
        };
        match self.office.answer_plain_reply(member, answer) {
            Ok(Ok(committed)) => {
                self.finish_answer_committed(member, &committed);
                let header = committed.reply_header.as_ref();
                let reply = SendResult {
                    id: header.map_or_else(|| committed.result.ask_id.clone(), |h| h.id.clone()),
                    thread_id: header
                        .map_or_else(|| committed.result.ask_id.clone(), |h| h.thread_id.clone()),
                    local_seq: header.map_or(0, |h| h.local_seq),
                    // The answer's reply header carries no origin-stream position.
                    origin_seq: 0,
                };
                Some(ok_reply::<org_proto::msg::MsgReply>(id, &reply))
            }
            Ok(Err(_)) => None,
            Err(error) => {
                crate::logged("msg.reply.answer", &error);
                Some(storage_err(id))
            }
        }
    }

    pub(super) fn handle_msg_accept(&self, member: &str, request: &Request) -> Response {
        let Ok(params) = request.params::<MsgAccept>() else {
            return invalid_params(request.id, MsgAccept::METHOD);
        };
        match self.office.msg_accept(member, params) {
            Ok(Ok(result)) => {
                if member == self.owner_id {
                    self.live.record_mailbox_change();
                }
                crate::federation::sync_native_message_relays(&self.office);
                self.notify_sat_sync();
                ok_reply::<MsgAccept>(request.id, &result)
            }
            Ok(Err(refusal)) => Response::error(request.id, refusal),
            Err(error) => {
                crate::logged("msg.accept", &error);
                storage_err(request.id)
            }
        }
    }

    pub(super) fn handle_msg_done(&self, member: &str, request: &Request) -> Response {
        let target_id = request
            .params::<org_proto::msg::MsgDone>()
            .ok()
            .map(|p| p.id);
        // Capture related question IDs before `mailbox.done` marks an `answer_candidate` done.
        let linked_qids: Vec<String> = target_id
            .as_deref()
            .and_then(|id| {
                self.office
                    .chat_inbox(
                        member,
                        org_proto::chat::ChatInboxParams {
                            include_all: true,
                            state: None,
                            because: None,
                            from: None,
                            thread_id: None,
                            cursor: None,
                            limit: Some(100),
                            has_file: None,
                            has_image: None,
                            exclude_plain_chat: false,
                        },
                    )
                    .ok()
                    .and_then(Result::ok)
                    .map(|page| {
                        page.items
                            .into_iter()
                            .find(|i| i.id == id)
                            .map(|i| i.related_message_ids)
                            .unwrap_or_default()
                    })
            })
            .unwrap_or_default();

        let resp = crate::msg_calls::answer(request, Some(&self.mailbox), Some(member), false)
            .unwrap_or_else(|| crate::msg_calls::unsupported(request.id));
        match &resp.outcome {
            org_proto::Outcome::Result(_) => {
                // High #1: only close watches owned by `member` (`asker_id == member`).
                if let Some(id) = target_id.as_deref() {
                    let _ = self.watcher.on_question_done_by(member, id);
                }
                for qid in &linked_qids {
                    let _ = self.watcher.on_question_done_by(member, qid);
                }
                resp
            }
            org_proto::Outcome::Error(err) if err.code == ErrorCode::NotFound => {
                // High #1: an asker has no recipient state for their own channel question; allow
                // `msg.done` on their own watched question ID to close that watch cleanly.
                if let Some(id) = target_id.as_deref() {
                    if self.watcher.on_question_done_by(member, id) {
                        let resolved_at = org_office::format_rfc3339_ms(
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map_or(0, |d| d.as_millis() as u64),
                        );
                        return ok_reply::<org_proto::msg::MsgDone>(
                            request.id,
                            &org_proto::msg::MsgDoneResult {
                                id: id.to_owned(),
                                resolved_at,
                            },
                        );
                    }
                }
                resp
            }
            _ => resp,
        }
    }
}
