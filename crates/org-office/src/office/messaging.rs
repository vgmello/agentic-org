//! Messaging, presence/status lines, `OrgFeed` replay, and mailbox store methods on [`Office`].
//! Sending messages, asks and answers with their files is in `send.rs`.

mod send;

use org_proto::ask::{ChatWaitAskResult, MsgWithdrawParams};
use org_proto::chat::{
    ChatChannelCreateParams, ChatChannelCreateResult, ChatChannelMembershipParams,
    ChatChannelMembershipResult, ChatChannelsParams, ChatChannelsResult, ChatConversationsParams,
    ChatConversationsResult, ChatInboxParams, ChatInboxResult, ChatMarkReadParams,
    ChatMarkReadResult, ChatMessagesParams, ChatMessagesResult, ChatMuteParams, ChatMuteResult,
    ChatReactParams, ChatReactResult, DmOpenParams, DmOpenResult, MsgAcceptParams, MsgAcceptResult,
};
use org_proto::directory::{
    MemberPresence, MemberPresenceChangedData, StatusSetParams, StatusSetResult,
};
use org_proto::msg::{HeaderPage, MessageHeader};
use org_proto::org::{OrgChangedData, Position};
use org_proto::{ApiError, ErrorCode};
use org_store::Id;

use crate::{
    error::OfficeError,
    messaging::{
        asks::WithdrawCommitted,
        ports::{ChannelOrigin, ChannelWatchQuery},
    },
    office::{storage, Office},
    store::open::{
        messaging_ops::{
            LocalTransitionInput, MailboxCommitInput, MailboxCommitOut, MailboxStored,
            NotifyCandidateOut, OwnerInboxEntry, PeekUnreadOut,
        },
        ChannelCreateOp, ChannelMembershipOp, ChannelMessagesForCallerRead, ChannelMessagesRawRead,
        ChannelOriginsRead, ChatInboxRead, ChatMarkReadOp, ChatMessagesRead, ChatMuteOp,
        ChatReactOp, ClaimMailboxReadOp, CommitMailboxMessageOp, ConversationByIdRead,
        DeliverAnswerCandidatesOp, DirectoryGeneration, DmOpenOp, FindReplyForAskRead,
        GetMailboxMessageRead, InspectAskStatusRead, ListActiveSnoozeDeadlinesRead,
        ListChannelsRead, ListConversationsRead, ListMailboxHeadersRead, MailboxCheckNotifyOp,
        MailboxDeferOp, MailboxUnsnoozeOp, MailboxUpdateStateOp, MsgAcceptOp, MsgWithdrawOp,
        OpenOwnerInboxRead, OrgChangesAfterRead, OrgReplayCanResumeRead, PeekUnreadRead,
    },
    time,
};

fn parse_member_id(raw: &str) -> Result<Id, ApiError> {
    Id::parse(raw).map_err(|_| ApiError::new(ErrorCode::NotBound, "invalid bound member id"))
}

impl Office {
    /// Sets or clears `member_id`'s self-reported status line (`status.set`).
    pub fn set_status(
        &self,
        member_id: &str,
        params: &StatusSetParams,
    ) -> Result<(StatusSetResult, MemberPresenceChangedData), ApiError> {
        let now_ms = self.monotonic_now_ms();
        self.runtime.set_status(member_id, params, now_ms)
    }

    /// Updates a member's runtime presence (used on session activity/connect/disconnect).
    pub fn set_presence(
        &self,
        member_id: &str,
        presence: MemberPresence,
    ) -> MemberPresenceChangedData {
        let now_ms = self.monotonic_now_ms();
        self.runtime.set_presence(member_id, presence, now_ms)
    }

    /// Reads committed organization changes after `after_seq` for `OrgFeed` replay (`subscribe`
    /// and `/api/v1/events/stream` resume).
    pub fn org_changes_after(
        &self,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<OrgChangedData>, OfficeError> {
        let (rows, _) = self
            .store
            .read(OrgChangesAfterRead {
                owner: self.effective_owner_for_ops(),
                after_seq,
                limit,
            })
            .map_err(storage)?;
        rows.map_err(|_| OfficeError::SnapshotRequired)
    }

    /// The replay head without loading the organization's teams, members, or projects.
    pub fn org_position(&self) -> Result<Position, OfficeError> {
        let (generation, _) = self.store.read(DirectoryGeneration).map_err(storage)?;
        Ok(crate::structure::snapshot::position(generation))
    }

    /// A bounded cursor check. False means the caller must take a fresh snapshot.
    pub fn can_resume_org_changes(&self, after: Position) -> Result<bool, OfficeError> {
        self.store
            .read(OrgReplayCanResumeRead { after })
            .map(|(valid, _)| valid)
            .map_err(storage)
    }

    /// Canonical journal incarnation of this open office store.
    pub fn journal_incarnation(&self) -> &str {
        self.identity.journal_incarnation.as_str()
    }

    pub fn dm_open(
        &self,
        caller: &str,
        params: DmOpenParams,
    ) -> Result<Result<DmOpenResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        self.store
            .run(DmOpenOp {
                here: self.identity.clone(),
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
                now_utc,
            })
            .map_err(storage)
    }

    pub fn list_channels(
        &self,
        caller: &str,
        params: ChatChannelsParams,
    ) -> Result<Result<ChatChannelsResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        let (res, _) = self
            .store
            .read(ListChannelsRead {
                viewer: caller_id,
                owner: self.effective_owner_for_ops(),
                params,
                now_utc,
            })
            .map_err(storage)?;
        Ok(Ok(res))
    }

    pub fn create_channel(
        &self,
        caller: &str,
        params: ChatChannelCreateParams,
    ) -> Result<Result<ChatChannelCreateResult, ApiError>, OfficeError> {
        if self.info.role == crate::model::OfficeRole::Satellite {
            return Ok(Err(ApiError::new(
                ErrorCode::NotAuthorized,
                "channels are managed by HQ",
            )));
        }
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        self.store
            .run(ChannelCreateOp {
                here: self.identity.clone(),
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
                now_utc,
            })
            .map_err(storage)
    }

    pub fn set_channel_membership(
        &self,
        caller: &str,
        params: ChatChannelMembershipParams,
        join: bool,
    ) -> Result<Result<ChatChannelMembershipResult, ApiError>, OfficeError> {
        if self.info.role == crate::model::OfficeRole::Satellite {
            return Ok(Err(ApiError::new(
                ErrorCode::NotAuthorized,
                "channels are managed by HQ",
            )));
        }
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        self.store
            .run(ChannelMembershipOp {
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
                join,
                now_utc,
            })
            .map_err(storage)
    }

    pub fn list_conversations(
        &self,
        caller: &str,
        params: ChatConversationsParams,
    ) -> Result<Result<ChatConversationsResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        let (res, _) = self
            .store
            .read(ListConversationsRead {
                viewer: caller_id,
                owner: self.effective_owner_for_ops(),
                params,
                now_utc,
            })
            .map_err(storage)?;
        Ok(Ok(res))
    }

    pub fn chat_inbox(
        &self,
        caller: &str,
        params: ChatInboxParams,
    ) -> Result<Result<ChatInboxResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let (res, _) = self
            .store
            .read(ChatInboxRead {
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
            })
            .map_err(storage)?;
        Ok(res)
    }

    pub fn chat_messages(
        &self,
        caller: &str,
        params: ChatMessagesParams,
    ) -> Result<Result<ChatMessagesResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        let (res, _) = self
            .store
            .read(ChatMessagesRead {
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
                now_utc,
            })
            .map_err(storage)?;
        Ok(res)
    }

    pub fn chat_mark_read(
        &self,
        caller: &str,
        params: ChatMarkReadParams,
    ) -> Result<Result<ChatMarkReadResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        self.store
            .run(ChatMarkReadOp {
                here: self.identity.clone(),
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
                now_utc,
            })
            .map_err(storage)
    }

    pub fn chat_mute(
        &self,
        caller: &str,
        params: ChatMuteParams,
    ) -> Result<Result<ChatMuteResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        self.store
            .run(ChatMuteOp {
                here: self.identity.clone(),
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
                now_utc,
            })
            .map_err(storage)
    }

    pub fn chat_react(
        &self,
        caller: &str,
        params: ChatReactParams,
    ) -> Result<Result<ChatReactResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        self.store
            .run(ChatReactOp {
                here: self.identity.clone(),
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
                now_utc,
            })
            .map_err(storage)
    }

    pub fn msg_accept(
        &self,
        caller: &str,
        params: MsgAcceptParams,
    ) -> Result<Result<MsgAcceptResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let org_seq = self.org_snapshot()?.position.seq;
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        self.store
            .run(MsgAcceptOp {
                here: self.identity.clone(),
                caller: caller_id,
                params,
                org_seq,
                now_utc,
            })
            .map_err(storage)
    }

    pub fn msg_withdraw(
        &self,
        caller: &str,
        params: MsgWithdrawParams,
    ) -> Result<Result<WithdrawCommitted, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let org_seq = self.org_snapshot()?.position.seq;
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        // Serialize revocation snapshot and withdrawal commit under `federation_io_lock` so a
        // concurrent `remove_satellite_office` cannot split provisional vs authoritative close
        // decisions (`TASK-52` P17-#2).
        let _guard = self
            .federation_io_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let removed_offices = super::invitations::removed_satellite_offices_locked(self)?;
        self.store
            .run(MsgWithdrawOp {
                here: self.identity.clone(),
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                params,
                org_seq,
                now_utc,
                removed_offices,
            })
            .map_err(storage)
    }

    pub fn inspect_ask_status(
        &self,
        caller: &str,
        ask_id: &str,
    ) -> Result<Result<ChatWaitAskResult, ApiError>, OfficeError> {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_ms = self.monotonic_now_ms();
        let (res, _) = self
            .store
            .read(InspectAskStatusRead {
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                ask_id: ask_id.to_owned(),
                now_ms,
            })
            .map_err(storage)?;
        Ok(res)
    }

    pub fn open_owner_inbox_entries(
        &self,
        limit: usize,
    ) -> Result<Vec<OwnerInboxEntry>, OfficeError> {
        let (rows, _) = self
            .store
            .read(OpenOwnerInboxRead {
                owner: self.effective_owner_for_ops(),
                limit,
            })
            .map_err(storage)?;
        Ok(rows)
    }

    /// Atomically delivers validated `answer_candidate` inbox entries (`WATCH-1`, `WATCH-3`, `WATCH-7`).
    pub fn deliver_answer_candidates(
        &self,
        conversation_id: &str,
        deliveries: Vec<crate::messaging::features::AnswerCandidateDelivery>,
    ) -> Result<Result<Vec<(String, Id)>, ApiError>, OfficeError> {
        let Ok(conv_id) = Id::parse(conversation_id) else {
            return Ok(Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid conversation id",
            )));
        };
        let org_seq = self.org_snapshot()?.position.seq;
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        self.store
            .run(DeliverAnswerCandidatesOp {
                here: self.identity.clone(),
                owner: self.effective_owner_for_ops(),
                conversation_id: conv_id,
                deliveries,
                org_seq,
                now_utc,
            })
            .map_err(storage)
    }

    /// Returns caller-visible messages in a channel (same visibility as `msg list`, capped at 200)
    /// for `channel.summarize` (`WATCH-10`).
    pub fn channel_messages_for_caller(
        &self,
        caller: &str,
        channel_ref: &str,
        limit: usize,
    ) -> Result<
        Result<
            (
                crate::messaging::records::ConversationRecord,
                Vec<crate::messaging::records::MessageRecord>,
            ),
            ApiError,
        >,
        OfficeError,
    > {
        let Ok(caller_id) = parse_member_id(caller) else {
            return Ok(Err(ApiError::new(ErrorCode::NotBound, "invalid caller")));
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        let (res, _) = self
            .store
            .read(ChannelMessagesForCallerRead {
                owner: self.effective_owner_for_ops(),
                caller: caller_id,
                channel_ref: channel_ref.to_owned(),
                limit,
                now_utc,
            })
            .map_err(storage)?;
        Ok(res)
    }

    /// Reads the bounded candidates of an office-local watcher pass (`WATCH-3/7`).
    pub fn messages_in_channel(
        &self,
        conversation_id: &str,
        query: ChannelWatchQuery<'_>,
    ) -> Result<Vec<crate::messaging::records::MessageRecord>, OfficeError> {
        let Ok(conv_id) = Id::parse(conversation_id) else {
            return Ok(Vec::new());
        };
        let (msgs, _) = self
            .store
            .read(ChannelMessagesRawRead {
                conversation_id: conv_id,
                query,
            })
            .map_err(storage)?;
        Ok(msgs)
    }

    /// Reads each origin's head for first-watch initialization.
    pub fn channel_origins(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<ChannelOrigin>, OfficeError> {
        let Ok(conv_id) = Id::parse(conversation_id) else {
            return Ok(Vec::new());
        };
        let (origins, _) = self
            .store
            .read(ChannelOriginsRead(conv_id))
            .map_err(storage)?;
        Ok(origins)
    }

    /// Reads one conversation (persisted or virtual auto-channel) by UUIDv7 ID.
    pub fn conversation_by_id(
        &self,
        conversation_id: &str,
    ) -> Result<Option<crate::messaging::records::ConversationRecord>, OfficeError> {
        let Ok(conv_id) = Id::parse(conversation_id) else {
            return Ok(None);
        };
        let now_utc = time::format_rfc3339_ms(self.monotonic_now_ms());
        let (conv, _) = self
            .store
            .read(ConversationByIdRead {
                conversation_id: conv_id,
                now_utc,
            })
            .map_err(storage)?;
        Ok(conv)
    }

    // ---- Low-level org-mailbox storage bridge methods ----

    pub fn mailbox_commit(
        &self,
        input: MailboxCommitInput,
    ) -> Result<Result<MailboxCommitOut, ApiError>, OfficeError> {
        self.store
            .run(CommitMailboxMessageOp {
                here: self.identity.clone(),
                input,
            })
            .map_err(storage)
    }

    /// Commits an office-originated system notice (`SenderKind::Office`, `OFFICE_SENDER`) to
    /// `to_member_id` (for example a `disk_alert` Problem notice to the lead, `TASK-333.86`).
    /// Authenticated against `self.identity.office_id` on cross-office satellite->HQ relay.
    pub fn emit_office_notice(
        &self,
        to_member_id: &str,
        kind: &str,
        priority: org_proto::msg::MessagePriority,
        subject: String,
        body: String,
    ) -> Result<Result<MailboxCommitOut, ApiError>, OfficeError> {
        use org_proto::msg::{
            json_string_len, Message, MessageHeader, MessageLifecycleState, Meta, OFFICE_SENDER,
        };
        let now = crate::time::format_rfc3339_ms(self.monotonic_now_ms());
        let id = self.mint_id().to_string();
        let org_position = self.org_snapshot()?.position;
        let to_display_name = self
            .load_employee(to_member_id)
            .ok()
            .flatten()
            .map(|e| e.name)
            .unwrap_or_else(|| to_member_id.to_owned());
        let header = MessageHeader {
            id: id.clone(),
            thread_id: id,
            reply_to: None,
            from_member_id: OFFICE_SENDER.to_owned(),
            from_display_name: format!("Office {}", self.info.office_id),
            to_member_id: to_member_id.to_owned(),
            to_display_name,
            kind: kind.to_owned(),
            priority,
            urgent: priority == org_proto::msg::MessagePriority::Urgent,
            subject: Some(subject),
            created_at: now,
            expires_at: None,
            ttl_ms: None,
            body_bytes: json_string_len(&body) as u64,
            meta_bytes: 2,
            local_seq: 0,
            state: MessageLifecycleState::Unread,
            triage_gen: 0,
            snoozed_until: None,
            snooze_after_task: false,
            snooze_note: None,
            read_at: None,
            expired_waiting_person: false,
            sender_kind: None,
            audience: None,
        };
        let out = self.mailbox_commit(MailboxCommitInput {
            message: Message {
                header,
                body,
                meta: Meta::new(),
                attachments: Vec::new(),
            },
            origin_office_id: self.identity.office_id.as_str().to_owned(),
            origin_incarnation: self.identity.journal_incarnation.as_str().to_owned(),
            origin_seq: None,
            org_position,
            content_hash: String::new(),
            initial_state: MessageLifecycleState::Unread,
        })?;
        if out.is_ok() {
            self.store.sync().map_err(storage)?;
        }
        Ok(out)
    }

    pub fn mailbox_claim_read(
        &self,
        to_member_id: &str,
        id: Option<&str>,
        now_utc: &str,
    ) -> Result<Result<Option<MailboxStored>, ApiError>, OfficeError> {
        let Ok(emp) = Id::parse(to_member_id) else {
            return Ok(Ok(None));
        };
        self.store
            .run(ClaimMailboxReadOp {
                here: self.identity.clone(),
                owner: self.effective_owner_for_ops(),
                to_member_id: emp,
                id: id.map(str::to_owned),
                now_utc: now_utc.to_owned(),
            })
            .map_err(storage)
    }

    pub fn mailbox_peek_unread(
        &self,
        to_member_id: &str,
        from_member_id: Option<&str>,
        urgent_only: bool,
        after_seq: Option<u64>,
        now_utc: &str,
    ) -> Result<PeekUnreadOut, OfficeError> {
        let Ok(emp) = Id::parse(to_member_id) else {
            return Ok(PeekUnreadOut {
                message: None,
                expired_ids: Vec::new(),
            });
        };
        let (out, _) = self
            .store
            .read(PeekUnreadRead {
                to_member_id: emp,
                owner: self.effective_owner_for_ops(),
                from_member_id: from_member_id.map(str::to_owned),
                urgent_only,
                after_seq,
                now_utc: now_utc.to_owned(),
            })
            .map_err(storage)?;
        Ok(out)
    }

    pub fn mailbox_get(&self, id: &str) -> Result<Option<MailboxStored>, OfficeError> {
        let (out, _) = self
            .store
            .read(GetMailboxMessageRead(
                id.to_owned(),
                self.effective_owner_for_ops(),
            ))
            .map_err(storage)?;
        Ok(out)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mailbox header query exposes explicit filter, sort, cursor, and pagination parameters"
    )]
    pub fn mailbox_list_headers(
        &self,
        scope_inbox: Option<&str>,
        scope_participant: Option<&str>,
        from_member_id: Option<&str>,
        thread_id: Option<&str>,
        unread_only: bool,
        include_snoozed: bool,
        cursor: Option<u64>,
        limit: u32,
    ) -> Result<HeaderPage, OfficeError> {
        let (page, _) = self
            .store
            .read(ListMailboxHeadersRead {
                scope_inbox: scope_inbox.and_then(|s| Id::parse(s).ok()),
                scope_participant: scope_participant.and_then(|s| Id::parse(s).ok()),
                from_member_id: from_member_id.map(str::to_owned),
                thread_id: thread_id.map(str::to_owned),
                unread_only,
                include_snoozed,
                cursor,
                limit,
            })
            .map_err(storage)?;
        Ok(page)
    }

    pub fn mailbox_find_reply_for_ask(
        &self,
        ask_id: &str,
        responder_id: &str,
    ) -> Result<Option<MailboxStored>, OfficeError> {
        let (found, _) = self
            .store
            .read(FindReplyForAskRead {
                ask_id: ask_id.to_owned(),
                responder_id: responder_id.to_owned(),
            })
            .map_err(storage)?;
        Ok(found)
    }

    pub fn mailbox_update_state_local(
        &self,
        input: LocalTransitionInput,
    ) -> Result<Result<MessageHeader, ApiError>, OfficeError> {
        self.store
            .run(MailboxUpdateStateOp {
                here: self.identity.clone(),
                input,
            })
            .map_err(storage)
    }

    pub fn mailbox_defer_local(
        &self,
        input: LocalTransitionInput,
    ) -> Result<Result<MessageHeader, ApiError>, OfficeError> {
        self.store
            .run(MailboxDeferOp {
                here: self.identity.clone(),
                input,
            })
            .map_err(storage)
    }

    pub fn mailbox_unsnooze_local(
        &self,
        input: LocalTransitionInput,
    ) -> Result<Result<MessageHeader, ApiError>, OfficeError> {
        self.store
            .run(MailboxUnsnoozeOp {
                here: self.identity.clone(),
                input,
            })
            .map_err(storage)
    }

    pub fn mailbox_check_notify(
        &self,
        to_member_id: &str,
        after_task: bool,
        urgent_only: bool,
        sweep_before_utc: &str,
        now_utc: &str,
    ) -> Result<Result<Vec<NotifyCandidateOut>, ApiError>, OfficeError> {
        let Ok(emp) = Id::parse(to_member_id) else {
            return Ok(Ok(Vec::new()));
        };
        self.store
            .run(MailboxCheckNotifyOp {
                here: self.identity.clone(),
                to_member_id: emp,
                after_task,
                urgent_only,
                sweep_before_utc: sweep_before_utc.to_owned(),
                now_utc: now_utc.to_owned(),
            })
            .map_err(storage)
    }

    pub fn mailbox_active_snooze_deadlines(
        &self,
    ) -> Result<Vec<(String, String, String)>, OfficeError> {
        let (rows, _) = self
            .store
            .read(ListActiveSnoozeDeadlinesRead)
            .map_err(storage)?;
        Ok(rows)
    }
}
