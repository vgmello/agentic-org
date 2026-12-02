//! `ReadOp` wrappers for asks, the owner inbox, channels, conversations and messages.

use org_proto::ask::ChatWaitAskResult;
use org_proto::attachments::AttachmentMeta;
use org_proto::chat::{
    ChatChannelsParams, ChatChannelsResult, ChatConversationsParams, ChatConversationsResult,
    ChatInboxParams, ChatInboxResult, ChatMessagesParams, ChatMessagesResult,
};
use org_proto::msg::MessageHeader;
use org_proto::ApiError;
use org_store::{Id, StoreError};

use crate::messaging::{
    asks::{self, AskCard},
    features::{self, to_wire_header, ChannelCatchup},
    files,
    ports::{ChannelOrigin, ChannelWatchQuery},
    records::{ConversationRecord, MessageRecord},
};
use crate::store::open::ReadOp;
use crate::tasks::ports::TasksRead;

pub struct InspectAskStatusRead {
    pub owner: Id,
    pub caller: Id,
    pub ask_id: String,
    pub now_ms: u64,
}

impl ReadOp for InspectAskStatusRead {
    type Out = Result<ChatWaitAskResult, ApiError>;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let owner = crate::organization::owner::effective_owner_id(snapshot, &self.owner)?;
        Ok(asks::inspect_ask_status(
            snapshot,
            &owner,
            &self.caller,
            &self.ask_id,
            self.now_ms,
        ))
    }
}

/// One unread owner inbox entry enriched with parsed [`AskCard`] metadata when present.
#[derive(Debug, Clone)]
pub struct OwnerInboxEntry {
    pub header: MessageHeader,
    pub body: String,
    pub card: Option<AskCard>,
    /// The message's files (`TASK-98.2`).
    pub attachments: Vec<AttachmentMeta>,
}

pub struct OpenOwnerInboxRead {
    pub owner: Id,
    pub limit: usize,
}

impl ReadOp for OpenOwnerInboxRead {
    type Out = Vec<OwnerInboxEntry>;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let owner = crate::organization::owner::effective_owner_id(snapshot, &self.owner)?;
        let rows = snapshot.owner_inbox_page(&owner, self.limit)?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let msg = row.message;
                let header = to_wire_header(&msg, Some(&row.delivery), row.local_seq);
                let card = asks::parse_ask_card(&msg);
                let attachments = files::metas(
                    &msg.attachments,
                    &msg.created_at,
                    msg.sender_employee_id.as_ref(),
                );
                OwnerInboxEntry {
                    header,
                    body: msg.body_markdown,
                    card,
                    attachments,
                }
            })
            .collect())
    }
}

// ---- ReadOps ----

pub struct ListChannelsRead {
    pub viewer: Id,
    pub owner: Id,
    pub params: ChatChannelsParams,
    pub now_utc: String,
}

impl ReadOp for ListChannelsRead {
    type Out = ChatChannelsResult;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let owner = crate::organization::owner::effective_owner_id(snapshot, &self.owner)?;
        Ok(features::list_channels(
            snapshot,
            &self.viewer,
            &owner,
            &self.params,
            &self.now_utc,
        )?)
    }
}

pub struct ListConversationsRead {
    pub viewer: Id,
    pub owner: Id,
    pub params: ChatConversationsParams,
    pub now_utc: String,
}

impl ReadOp for ListConversationsRead {
    type Out = ChatConversationsResult;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let owner = crate::organization::owner::effective_owner_id(snapshot, &self.owner)?;
        Ok(features::list_conversations(
            snapshot,
            &self.viewer,
            &owner,
            &self.params,
            &self.now_utc,
        )?)
    }
}

pub struct ChatInboxRead {
    pub owner: Id,
    pub caller: Id,
    pub params: ChatInboxParams,
}

impl ReadOp for ChatInboxRead {
    type Out = Result<ChatInboxResult, ApiError>;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let owner = crate::organization::owner::effective_owner_id(snapshot, &self.owner)?;
        Ok(features::list_chat_inbox(
            snapshot,
            &owner,
            &self.caller,
            &self.params,
        ))
    }
}

pub struct ChatMessagesRead {
    pub owner: Id,
    pub caller: Id,
    pub params: ChatMessagesParams,
    pub now_utc: String,
}

impl ReadOp for ChatMessagesRead {
    type Out = Result<ChatMessagesResult, ApiError>;
    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let owner = crate::organization::owner::effective_owner_id(snapshot, &self.owner)?;
        Ok(features::list_chat_messages(
            snapshot,
            &owner,
            &self.caller,
            &self.params,
            &self.now_utc,
        ))
    }
}

/// Reads caller-visible messages in a channel (same visibility as `msg list`, capped at 200)
/// for `channel.summarize` (`WATCH-10`).
pub struct ChannelMessagesForCallerRead {
    pub owner: Id,
    pub caller: Id,
    pub channel_ref: String,
    pub limit: usize,
    pub now_utc: String,
}

impl ReadOp for ChannelMessagesForCallerRead {
    type Out = Result<(ConversationRecord, Vec<MessageRecord>), ApiError>;

    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let owner = crate::organization::owner::effective_owner_id(snapshot, &self.owner)?;
        Ok(features::channel_messages_for_caller(
            snapshot,
            &owner,
            &self.caller,
            &self.channel_ref,
            self.limit,
            &self.now_utc,
        ))
    }
}

/// Reads the caller's new channel messages after its read marker for a `since_read` digest
/// (`TASK-99` rung 3), oldest first, at most `limit`.
pub struct ChannelCatchupRead {
    pub owner: Id,
    pub caller: Id,
    pub channel_ref: String,
    pub limit: usize,
    pub now_utc: String,
}

impl ReadOp for ChannelCatchupRead {
    type Out = Result<ChannelCatchup, ApiError>;

    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let owner = crate::organization::owner::effective_owner_id(snapshot, &self.owner)?;
        Ok(features::channel_catchup_for_caller(
            snapshot,
            &owner,
            &self.caller,
            &self.channel_ref,
            self.limit,
            &self.now_utc,
        ))
    }
}

/// Reads bounded candidates for the office-local channel watcher (`WATCH-3/7`).
pub struct ChannelMessagesRawRead<'a> {
    pub conversation_id: Id,
    pub query: ChannelWatchQuery<'a>,
}

impl ReadOp for ChannelMessagesRawRead<'_> {
    type Out = Vec<MessageRecord>;

    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        Ok(snapshot.channel_watch_messages(&self.conversation_id, self.query)?)
    }
}

pub struct ChannelOriginsRead(pub Id);

impl ReadOp for ChannelOriginsRead {
    type Out = Vec<ChannelOrigin>;

    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        Ok(snapshot.channel_origins(&self.0)?)
    }
}

/// Reads one conversation (persisted or virtual auto-channel) by ID (`WATCH-3/6`).
pub struct ConversationByIdRead {
    pub conversation_id: Id,
    pub now_utc: String,
}

impl ReadOp for ConversationByIdRead {
    type Out = Option<ConversationRecord>;

    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        if let Some(conv) = snapshot.conversation(&self.conversation_id)? {
            return Ok(Some(conv));
        }
        let autos = features::virtual_auto_channels(snapshot, &self.now_utc)?;
        Ok(autos.into_iter().find(|c| c.id == self.conversation_id))
    }
}
