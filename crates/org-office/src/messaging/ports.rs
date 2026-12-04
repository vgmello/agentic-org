//! Engine-independent read and write ports for the messaging family (`doc-90`, `ENG-1`).
//!
//! Extends [`ProjectsRead`] and [`ProjectsWrite`] so messaging operations validate active
//! employees, teams, and projects in one consistent snapshot or transaction.

use std::collections::{BTreeMap, BTreeSet};

use org_proto::{
    attachments::AttachmentFilter,
    chat::DeliveredBecause,
    msg::{MessageHeader, MessageLifecycleState, NotifyReason},
    resume::ResumeInboxSummary,
};
use org_store::{Engine, EngineError, Id};

use crate::projects::ports::{ProjectsRead, ProjectsWrite};

use super::records::{
    ConversationPreferenceRecord, ConversationReadMarkerRecord, ConversationRecord,
    MessageAttachmentRecord, MessageReactionRecord, MessageRecord, ParticipantAnswerFile,
    RecipientStateRecord,
};

/// One file bound to a message or to an ask answer, found by its attachment ID (`TASK-98.2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundMessageFile {
    /// The message the file is on, or the ask an answer's file answers.
    pub message_id: String,
    /// The answerer, for a file on an ask answer.
    pub answerer: Option<Id>,
    pub file: MessageAttachmentRecord,
}

/// The chronological order key of a message in a single conversation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MessagePosition {
    pub created_at: String,
    pub local_seq: u64,
    pub id: String,
}

/// Activity metadata for one conversation, computed for an authorized viewer.
#[derive(Debug, Default)]
pub struct ConversationActivity {
    pub unread_count: u64,
    pub new_message_count: u64,
    pub last_read_message_id: Option<String>,
    pub last_read_at: Option<String>,
    pub last_message_id: Option<String>,
    pub last_message_at: Option<String>,
}

/// Predicates evaluated before selecting or counting a conversation page.
#[derive(Debug, Default, Clone, Copy)]
pub struct ConversationMessageFilter<'a> {
    pub after_time: Option<&'a str>,
    pub after_position: Option<&'a MessagePosition>,
    pub before_sequence: Option<u64>,
    pub thread_id: Option<&'a str>,
    pub skip_sender: Option<&'a Id>,
    pub top_level_only: bool,
    pub attachments: AttachmentFilter,
}

/// A projected message with the sequence that the wire cursor uses.
#[derive(Debug, Clone)]
pub struct SequencedMessage {
    pub message: MessageRecord,
    pub local_seq: u64,
}

#[derive(Debug)]
pub struct ThreadActivity {
    pub reply_count: u64,
    pub latest_reply_at: String,
}

#[derive(Debug, Default)]
pub struct ChatMessageDetails {
    pub reactions: Vec<MessageReactionRecord>,
    pub answer: Option<ParticipantAnswerFile>,
}

/// Filters and paging for a recipient's browser and agent inbox.
#[derive(Debug, Clone, Copy, Default)]
pub struct InboxQuery<'a> {
    pub state: Option<MessageLifecycleState>,
    pub because: Option<DeliveredBecause>,
    pub sender: Option<&'a Id>,
    pub thread_id: Option<&'a str>,
    pub attachments: AttachmentFilter,
    pub exclude_plain_chat: bool,
    pub cursor: Option<u64>,
    pub limit: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct MailboxHeaderQuery<'a> {
    pub inbox: Option<&'a Id>,
    pub participant: Option<&'a Id>,
    pub sender: Option<&'a str>,
    pub thread_id: Option<&'a str>,
    pub unread_only: bool,
    pub include_snoozed: bool,
    pub cursor: Option<u64>,
    pub limit: usize,
}

#[derive(Debug, Clone)]
pub struct InboxDelivery {
    pub delivery: RecipientStateRecord,
    pub message: MessageRecord,
    pub local_seq: u64,
}

#[derive(Debug, Clone)]
pub struct MailboxMessage {
    pub message: MessageRecord,
    pub first_recipient: Option<RecipientStateRecord>,
    pub local_seq: u64,
}

#[derive(Debug, Default)]
pub struct UnreadPeek {
    pub current: Option<InboxDelivery>,
    pub expired_ids: Vec<String>,
}

/// One origin's current head in a channel, used to initialize watcher watermarks.
#[derive(Debug, Clone)]
pub struct ChannelOrigin {
    pub office_id: Id,
    pub incarnation: String,
    pub sequence: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct ChannelWatchQuery<'a> {
    pub watermarks: &'a BTreeMap<String, u64>,
    pub open_questions: &'a [&'a str],
    pub context_limit: usize,
    pub per_origin_limit: usize,
    /// A global pending budget that preserves the sequence prefix of each origin.
    pub pending_limit: Option<usize>,
}

/// Choose how many items to take from each ordered origin without taking any
/// item before its predecessor. The caller supplies the chronological head order.
pub fn channel_pending_counts<T>(
    prefixes: &[Vec<T>],
    limit: usize,
    compare: impl Fn(&T, &T) -> std::cmp::Ordering,
) -> Vec<usize> {
    let mut counts = vec![0; prefixes.len()];
    for _ in 0..limit {
        let next = prefixes
            .iter()
            .enumerate()
            .filter_map(|(origin, rows)| rows.get(counts[origin]).map(|row| (origin, row)))
            .min_by(|(_, a), (_, b)| compare(a, b));
        let Some((origin, _)) = next else { break };
        counts[origin] += 1;
    }
    counts
}

/// The task-completion and clock inputs used to decide which snoozed deliveries can wake.
#[derive(Clone, Copy)]
pub struct SnoozeWakeQuery {
    pub after_task: bool,
    pub now_ms: Option<u64>,
}

impl SnoozeWakeQuery {
    /// Per mailbox triage rules, an unparseable supplied deadline is already due.
    pub fn reason(self, deadline: Option<&str>, wake_after_task: bool) -> Option<NotifyReason> {
        let time_due =
            deadline.is_some_and(
                |at| match (crate::time::parse_rfc3339_ms(at), self.now_ms) {
                    (Some(deadline), Some(now)) => deadline <= now,
                    _ => true,
                },
            );
        if time_due {
            Some(NotifyReason::Due)
        } else if self.after_task && wake_after_task {
            Some(NotifyReason::AfterTask)
        } else {
            None
        }
    }
}

/// Orders real deadlines by instant, then malformed deadlines by text, then undated snoozes.
pub fn compare_snoozed(a: &InboxDelivery, b: &InboxDelivery) -> std::cmp::Ordering {
    compare_snooze_deadlines(
        a.delivery.snoozed_until.as_deref(),
        b.delivery.snoozed_until.as_deref(),
    )
    .then_with(|| (b.local_seq, &b.message.id).cmp(&(a.local_seq, &a.message.id)))
}

pub fn compare_snooze_deadlines(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => match (
            crate::time::parse_rfc3339_ms(x),
            crate::time::parse_rfc3339_ms(y),
        ) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => x.cmp(y),
        },
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Read-only queries over the messaging projection (`protected/messaging.db` on SQLite,
/// `MessagingTables` on Memory).
pub trait MessagingRead: ProjectsRead {
    fn conversation(&self, id: &Id) -> Result<Option<ConversationRecord>, EngineError>;
    fn conversations(&self) -> Result<Vec<ConversationRecord>, EngineError> {
        self.conversation_catalog(true)
    }
    fn conversation_catalog(
        &self,
        include_children: bool,
    ) -> Result<Vec<ConversationRecord>, EngineError>;
    fn active_conversation_memberships(&self, employee: &Id) -> Result<BTreeSet<Id>, EngineError>;
    fn load_conversation_children(
        &self,
        conversations: &mut [ConversationRecord],
    ) -> Result<(), EngineError>;
    fn conversation_activity(
        &self,
        conversation_ids: &[Id],
        viewer: &Id,
    ) -> Result<BTreeMap<Id, ConversationActivity>, EngineError>;
    fn message(&self, id: &str) -> Result<Option<MessageRecord>, EngineError> {
        Ok(self.message_with_local_seq(id)?.map(|(message, _)| message))
    }
    /// Fetches a message and its local sequence together. A row without local metadata
    /// leaves the sequence absent so the caller can apply its wire fallback.
    fn message_with_local_seq(
        &self,
        id: &str,
    ) -> Result<Option<(MessageRecord, Option<u64>)>, EngineError>;
    fn message_conversation(&self, message_id: &str) -> Result<Option<Id>, EngineError>;
    /// A bounded chronological slice. Newest selection takes the tail, preserving display order.
    fn conversation_message_page(
        &self,
        conversation_id: &Id,
        filter: ConversationMessageFilter<'_>,
        newest: bool,
        limit: usize,
    ) -> Result<Vec<SequencedMessage>, EngineError>;
    fn count_conversation_messages(
        &self,
        conversation_id: &Id,
        filter: ConversationMessageFilter<'_>,
    ) -> Result<u64, EngineError>;
    fn inbox_page(
        &self,
        employee_id: &Id,
        query: InboxQuery<'_>,
    ) -> Result<Vec<InboxDelivery>, EngineError>;
    /// Every snoozed message ID matching `query`'s filters, in snoozed page order.
    /// Its state, cursor and limit are ignored.
    fn snoozed_inbox_order(
        &self,
        employee_id: &Id,
        query: InboxQuery<'_>,
    ) -> Result<Vec<String>, EngineError>;
    fn owner_inbox_page(&self, owner: &Id, limit: usize)
        -> Result<Vec<InboxDelivery>, EngineError>;
    fn mailbox_headers(
        &self,
        query: MailboxHeaderQuery<'_>,
    ) -> Result<Vec<MessageHeader>, EngineError>;
    fn mailbox_message(&self, message_id: &str) -> Result<Option<MailboxMessage>, EngineError>;
    /// Earliest reply from the responder (or office delivery failure) addressed to the asker.
    fn mailbox_reply_for_ask(
        &self,
        message_id: &str,
        responder: &str,
    ) -> Result<Option<MailboxMessage>, EngineError>;
    /// The position of a named message in the conversation, or its latest position.
    fn message_position(
        &self,
        conversation_id: &Id,
        message_id: Option<&str>,
    ) -> Result<Option<MessagePosition>, EngineError>;
    /// Employee senders who authored the root or replied in the thread.
    fn thread_authors(&self, conversation_id: &Id, root_id: &str) -> Result<Vec<Id>, EngineError>;
    fn thread_activity(
        &self,
        conversation_id: &Id,
        roots: &[&str],
    ) -> Result<BTreeMap<String, ThreadActivity>, EngineError>;
    fn chat_message_details(
        &self,
        message_ids: &[&str],
    ) -> Result<BTreeMap<String, ChatMessageDetails>, EngineError>;
    fn channel_origins(&self, conversation_id: &Id) -> Result<Vec<ChannelOrigin>, EngineError>;
    /// Pending origin prefixes with the latest judged context, or no rows when nothing is pending.
    fn channel_watch_messages(
        &self,
        conversation_id: &Id,
        query: ChannelWatchQuery<'_>,
    ) -> Result<Vec<MessageRecord>, EngineError>;
    fn messages_in_conversation(
        &self,
        conversation_id: &Id,
    ) -> Result<Vec<MessageRecord>, EngineError>;
    fn all_messages(&self) -> Result<Vec<MessageRecord>, EngineError>;
    fn due_default_ask_ids(
        &self,
        office_id: &Id,
        now_utc: &str,
    ) -> Result<Vec<String>, EngineError>;
    fn has_reply_kind(&self, message_id: &str, kind: &str) -> Result<bool, EngineError>;
    fn recipient_state(
        &self,
        message_id: &str,
        employee_id: &Id,
    ) -> Result<Option<RecipientStateRecord>, EngineError>;
    fn recipient_states_for_employee(
        &self,
        employee_id: &Id,
    ) -> Result<Vec<RecipientStateRecord>, EngineError>;
    fn recipient_states_for_participant(
        &self,
        conversation_id: &Id,
        employee_id: &Id,
    ) -> Result<Vec<RecipientStateRecord>, EngineError>;
    /// A message's recipient states in employee ID order.
    fn recipient_states_for_message(
        &self,
        message_id: &str,
    ) -> Result<Vec<RecipientStateRecord>, EngineError>;
    /// Snoozed states with a wall-clock deadline.
    fn snoozed_recipient_states(&self) -> Result<Vec<RecipientStateRecord>, EngineError>;
    /// A named delivery or the recipient's first unread by origin sequence and message ID.
    fn claimable_delivery(
        &self,
        employee_id: &Id,
        message_id: Option<&str>,
    ) -> Result<Option<InboxDelivery>, EngineError>;
    /// Visits eligible unread deliveries and all snoozes that can wake, without attachments.
    fn visit_notification_deliveries(
        &self,
        employee_id: &Id,
        snoozes: SnoozeWakeQuery,
        urgent_only: bool,
        sweep_before_utc: &str,
        visit: &mut dyn FnMut(InboxDelivery),
    ) -> Result<(), EngineError>;
    /// The oldest wake-eligible unread delivery plus the first 100 expired matches.
    fn peek_unread(
        &self,
        employee_id: &Id,
        owner: &Id,
        from: Option<&str>,
        urgent_only: bool,
        after_seq: Option<u64>,
        now_utc: &str,
    ) -> Result<UnreadPeek, EngineError>;
    fn read_marker(
        &self,
        conversation_id: &Id,
        viewer_employee_id: &Id,
    ) -> Result<Option<ConversationReadMarkerRecord>, EngineError>;
    fn preferences(
        &self,
        conversation_id: &Id,
        viewer_employee_id: &Id,
    ) -> Result<Vec<ConversationPreferenceRecord>, EngineError>;
    fn reactions_for_message(
        &self,
        message_id: &str,
    ) -> Result<Vec<MessageReactionRecord>, EngineError>;
    fn answer_for_message(
        &self,
        message_id: &str,
    ) -> Result<Option<ParticipantAnswerFile>, EngineError>;
    /// Highest `origin_sequence` allocated by `(origin_office_id, origin_incarnation)`.
    fn max_origin_sequence(
        &self,
        origin_office_id: &Id,
        origin_incarnation: &str,
    ) -> Result<u64, EngineError>;
    /// Highest `origin_sequence` across all recipient states owned by `(owner_office_id, origin_incarnation)`.
    fn max_state_sequence(
        &self,
        owner_office_id: &Id,
        origin_incarnation: &str,
    ) -> Result<u64, EngineError>;
    /// Highest local sequence across all messages (for `org-mailbox` cursor paging).
    fn max_local_seq(&self) -> Result<u64, EngineError>;
    /// Office-local sequence assigned to `message_id`, even if its message row is absent.
    fn message_local_seq(&self, message_id: &str) -> Result<Option<u64>, EngineError>;
    /// The message or ask-answer file whose attachment ID is `attachment_id`.
    fn message_file(&self, attachment_id: &str) -> Result<Option<BoundMessageFile>, EngineError>;
    /// Bounded caller-scoped unread inbox counts and newest unread headers (`TASK-220`).
    fn unread_inbox_summary(
        &self,
        employee_id: &Id,
        limit: usize,
    ) -> Result<ResumeInboxSummary, EngineError>;
    /// Bounded open ask candidates `(message, caller_is_recipient)` for `employee_id`.
    fn open_asks_for_employee(
        &self,
        employee_id: &Id,
        now_utc: &str,
        caller_is_person: bool,
        limit: usize,
    ) -> Result<Vec<(MessageRecord, bool)>, EngineError>;
}

/// Write operations on the messaging projection during a transaction.
pub trait MessagingWrite: MessagingRead + ProjectsWrite {
    fn put_conversation(&mut self, record: &ConversationRecord) -> Result<(), EngineError>;
    fn remove_conversation(&mut self, id: &Id) -> Result<(), EngineError>;
    fn put_message(&mut self, record: &MessageRecord, local_seq: u64) -> Result<(), EngineError>;
    fn remove_message(&mut self, id: &str) -> Result<(), EngineError>;
    fn put_recipient_state(&mut self, record: &RecipientStateRecord) -> Result<(), EngineError>;
    fn remove_recipient_states_for_participant(
        &mut self,
        conversation_id: &Id,
        employee_id: &Id,
    ) -> Result<(), EngineError>;
    fn put_read_marker(&mut self, record: &ConversationReadMarkerRecord)
        -> Result<(), EngineError>;
    fn put_preferences(
        &mut self,
        conversation_id: &Id,
        viewer_employee_id: &Id,
        prefs: &[ConversationPreferenceRecord],
    ) -> Result<(), EngineError>;
    fn put_participant_reactions(
        &mut self,
        message_id: &str,
        employee_id: &Id,
        reactions: &[MessageReactionRecord],
    ) -> Result<(), EngineError>;
    fn put_participant_answer(&mut self, answer: &ParticipantAnswerFile)
        -> Result<(), EngineError>;
    fn remove_participant_answer(
        &mut self,
        message_id: &str,
        employee_id: &Id,
    ) -> Result<(), EngineError>;
}

pub trait MessagingEngine: Engine<Tx: MessagingWrite, Snapshot: MessagingRead> {}

impl<E> MessagingEngine for E where E: Engine<Tx: MessagingWrite, Snapshot: MessagingRead> {}
