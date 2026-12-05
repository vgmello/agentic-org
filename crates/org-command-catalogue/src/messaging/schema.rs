//! Shared field schemas and error sets for the messaging domain.

use org_command::{Field, Type};
use org_proto::ErrorCode;

use crate::shared::STRING_TYPE;

pub(super) const READ_ERRORS: &[ErrorCode] = &[
    ErrorCode::InvalidRequest,
    ErrorCode::NotAuthorized,
    ErrorCode::NotBound,
    ErrorCode::NotFound,
    ErrorCode::Unavailable,
];

pub(super) const WRITE_ERRORS: &[ErrorCode] = &[
    ErrorCode::InvalidRequest,
    ErrorCode::NotAuthorized,
    ErrorCode::NotBound,
    ErrorCode::NotFound,
    ErrorCode::UnknownRecipient,
    ErrorCode::Conflict,
    ErrorCode::AlreadyExists,
    ErrorCode::TooLarge,
    ErrorCode::Unsupported,
    ErrorCode::Unavailable,
];

pub(super) const MENTION_FIELDS: &[Field] = &[
    Field::required("employee_id", Type::String, "Mentioned employee UUIDv7"),
    Field::required("handle", Type::String, "Mentioned employee handle"),
    Field::required(
        "display_name",
        Type::String,
        "Mentioned employee display name",
    ),
];

pub(super) const MENTION_TYPE: Type = Type::Object(MENTION_FIELDS);

const RECIPIENT_PRESENCE_ITEM: &[Field] = &[
    Field::required("member_id", Type::String, "Recipient employee UUIDv7"),
    Field::required(
        "presence",
        Type::String,
        "Recipient presence when sent (e.g. available, busy, asleep, offline)",
    ),
    Field::optional("detail", Type::String, "What the presence means right now"),
    Field::optional(
        "away_since",
        Type::String,
        "RFC 3339 UTC time the recipient went away",
    ),
];

const RECIPIENT_PRESENCE_TYPE: Type = Type::Object(RECIPIENT_PRESENCE_ITEM);

/// Each recipient's presence when the message or ask was sent.
pub(super) const RECIPIENT_PRESENCE_FIELD: Field = Field::required(
    "recipient_presence",
    Type::List(&RECIPIENT_PRESENCE_TYPE),
    "Each recipient's presence when sent (empty when none was reported)",
);

/// The agents the office woke to handle the message or ask.
pub(super) const WOKE_AGENTS_FIELD: Field = Field::required(
    "woke_agents",
    Type::List(&STRING_TYPE),
    "Agent employee UUIDv7s the office woke for it",
);

pub(super) const MSG_SEND_INPUT: &[Field] = &[
    Field::required(
        "to",
        Type::String,
        "Recipient @handle, employee ID, bare handle, owner, #channel, or conversation UUIDv7",
    ),
    Field::optional("body", Type::String, "Message body (Markdown)"),
    Field::optional("subject", Type::String, "Optional short subject"),
    Field::optional(
        "kind",
        Type::Enum(&["msg", "handoff", "announcement", "reply", "info"]),
        "Message kind (default: msg)",
    ),
    Field::optional(
        "priority",
        Type::Enum(&["normal", "high", "urgent"]),
        "Message priority (default: normal)",
    ),
    Field::optional(
        "reply_to",
        Type::String,
        "Message ID being replied to in a thread",
    ),
    Field::optional(
        "also_in_channel",
        Type::Boolean,
        "Mirror a thread reply into the main channel timeline",
    ),
    Field::optional(
        "reason",
        Type::String,
        "Announcement reason (required for --kind announcement)",
    ),
    Field::optional(
        "attach",
        Type::List(&STRING_TYPE),
        "Local file path to upload and attach (repeatable)",
    ),
    Field::optional(
        "attachment_id",
        Type::List(&STRING_TYPE),
        "Pre-uploaded attachment UUIDv7 to attach (repeatable)",
    ),
];

pub(super) const MSG_SEND_OUTPUT: &[Field] = &[
    Field::required("id", Type::String, "Committed message UUIDv7"),
    Field::required("conversation_id", Type::String, "Conversation UUIDv7"),
    Field::required("thread_id", Type::String, "Thread root message ID"),
    Field::required("local_seq", Type::Integer, "Local office message sequence"),
    Field::required(
        "origin_seq",
        Type::Integer,
        "Origin office message sequence",
    ),
    Field::required(
        "mentions",
        Type::List(&MENTION_TYPE),
        "Resolved employee mentions recorded by the office",
    ),
    Field::optional(
        "mentions_outside_conversation",
        Type::List(&STRING_TYPE),
        "Active employee @handles mentioned who are not participants in this conversation (not notified)",
    ),
    Field::required(
        "unmatched_mentions",
        Type::List(&STRING_TYPE),
        "@handles that did not match an active employee",
    ),
    RECIPIENT_PRESENCE_FIELD,
    WOKE_AGENTS_FIELD,
];

pub(super) const MSG_REPLY_INPUT: &[Field] = &[
    Field::required("id", Type::String, "Message or ask ID being replied to"),
    Field::optional("body", Type::String, "Reply body (Markdown)"),
    Field::optional("subject", Type::String, "Optional subject override"),
    Field::optional(
        "priority",
        Type::Enum(&["normal", "high", "urgent"]),
        "Reply priority (default: normal)",
    ),
    Field::optional(
        "also_in_channel",
        Type::Boolean,
        "Mirror a thread reply into the main channel timeline (text replies only)",
    ),
    Field::optional(
        "answer",
        Type::String,
        "JSON array of structured question answers (or object) for a structured ask",
    ),
    Field::optional(
        "attach",
        Type::List(&STRING_TYPE),
        "Local file path to upload and attach (repeatable)",
    ),
    Field::optional(
        "attachment_id",
        Type::List(&STRING_TYPE),
        "Pre-uploaded attachment UUIDv7 to attach (repeatable)",
    ),
];

pub(super) const MSG_REPLY_OUTPUT: &[Field] = &[
    Field::required("id", Type::String, "Committed reply or answered ask UUIDv7"),
    Field::optional("thread_id", Type::String, "Thread root message ID"),
    Field::optional("local_seq", Type::Integer, "Local office sequence"),
    Field::optional("origin_seq", Type::Integer, "Origin office sequence"),
    Field::optional(
        "conversation_id",
        Type::String,
        "Conversation UUIDv7 when answering an ask",
    ),
    Field::optional(
        "answer",
        Type::String,
        "Recorded answer JSON when answering an ask",
    ),
];

pub(super) const MSG_INBOX_INPUT: &[Field] = &[
    Field::optional(
        "all",
        Type::Boolean,
        "Include read, snoozed, and done messages in addition to unread",
    ),
    Field::optional(
        "state",
        Type::Enum(&["unread", "snoozed", "read", "done"]),
        "Filter by recipient lifecycle state (e.g. snoozed)",
    ),
    Field::optional(
        "from",
        Type::String,
        "Filter by sender employee ID or handle",
    ),
    Field::optional("thread", Type::String, "Filter by thread root message ID"),
    Field::optional(
        "because",
        Type::Enum(&[
            "addressed",
            "mention",
            "thread_reply",
            "announcement",
            "answer_candidate",
        ]),
        "Filter by inbox delivery reason",
    ),
];

pub(super) const MSG_INBOX_ITEM_FIELDS: &[Field] = &[
    Field::required("id", Type::String, "Message ID"),
    Field::required("conversation_id", Type::String, "Conversation ID"),
    Field::required("thread_id", Type::String, "Thread root ID"),
    Field::optional("reply_to", Type::String, "Replied-to message ID"),
    Field::required("from_member_id", Type::String, "Sender member ID"),
    Field::required("from_display_name", Type::String, "Sender display name"),
    Field::optional(
        "sender_kind",
        Type::Enum(&["person", "agent"]),
        "Office-verified sender kind (absent for office/unknown senders)",
    ),
    Field::optional(
        "audience",
        Type::Enum(&["human", "agent_only"]),
        "Conversation audience: human (human participant or channel) or agent_only",
    ),
    Field::required("kind", Type::String, "Message kind"),
    Field::required("priority", Type::String, "Message priority"),
    Field::required("urgent", Type::Boolean, "Whether the message is urgent"),
    Field::optional("subject", Type::String, "Optional subject"),
    Field::required("created_at", Type::String, "RFC 3339 UTC timestamp"),
    Field::required("state", Type::String, "Recipient triage state"),
    Field::required(
        "delivered_because",
        Type::Enum(&[
            "addressed",
            "mention",
            "thread_reply",
            "announcement",
            "answer_candidate",
        ]),
        "Why this item is in the caller's inbox",
    ),
    Field::required("local_seq", Type::Integer, "Local office sequence"),
    ATTACHMENTS_FIELD,
];

pub(super) const MSG_READ_INPUT: &[Field] = &[Field::optional(
    "id",
    Type::String,
    "Specific message ID to read (omit to claim the next unread message)",
)];

const ASK_OPTION_FIELDS: &[Field] = &[
    Field::required("id", Type::String, "Unique option ID"),
    Field::required("label", Type::String, "Short option label"),
    Field::optional(
        "description",
        Type::String,
        "Optional one-line option description",
    ),
];

const ASK_OPTION_TYPE: Type = Type::Object(ASK_OPTION_FIELDS);

const ASK_QUESTION_FIELDS: &[Field] = &[
    Field::required("id", Type::String, "Unique question ID"),
    Field::required(
        "question_type",
        Type::Enum(&["choice", "yes_no", "free_text"]),
        "Question component type",
    ),
    Field::required("prompt", Type::String, "Question prompt text"),
    Field::optional(
        "options",
        Type::List(&ASK_OPTION_TYPE),
        "Choice options (1..=6)",
    ),
    Field::optional(
        "allow_multiple",
        Type::Boolean,
        "Multi-select checkboxes for choice questions",
    ),
    Field::optional(
        "default_value",
        Type::String,
        "Optional default option ID or yes/no",
    ),
    Field::optional(
        "optional",
        Type::Boolean,
        "Whether the question may be skipped",
    ),
];

pub(super) const ASK_QUESTION_TYPE: Type = Type::Object(ASK_QUESTION_FIELDS);

pub(super) const ASK_FIELD: Field = Field::optional(
    "ask",
    Type::Object(&[
        Field::required(
            "questions",
            Type::List(&ASK_QUESTION_TYPE),
            "Structured ask questions",
        ),
        Field::optional(
            "required",
            Type::Boolean,
            "Whether the ask requires a reply",
        ),
        Field::optional("wait_until", Type::String, "Wait deadline"),
        Field::optional("default_at", Type::String, "Default answer deadline"),
        Field::optional("status", Type::String, "Current ask status"),
    ]),
    "Structured request details",
);

const ATTACHMENT_META_FIELDS: &[Field] = &[
    Field::required(
        "id",
        Type::String,
        "Attachment UUIDv7 for `file fetch --id`",
    ),
    Field::required("title", Type::String, "Attachment display title"),
    Field::required("filename", Type::String, "Original filename"),
    Field::optional("description", Type::String, "Optional short description"),
    Field::required("artifact_status", Type::String, "Review lifecycle status"),
    Field::required("mime_type", Type::String, "Canonical MIME type"),
    Field::required("byte_count", Type::Integer, "Stored size in bytes"),
    Field::optional("width", Type::Integer, "Image width in pixels"),
    Field::optional("height", Type::Integer, "Image height in pixels"),
    Field::optional("page_count", Type::Integer, "PDF page count"),
    Field::required(
        "uploaded_by_employee_id",
        Type::String,
        "Uploader employee UUIDv7",
    ),
    Field::required("created_at", Type::String, "RFC 3339 creation time"),
];

const ATTACHMENT_META_TYPE: Type = Type::Object(ATTACHMENT_META_FIELDS);

const ATTACHMENTS_FIELD: Field = Field::optional(
    "attachments",
    Type::List(&ATTACHMENT_META_TYPE),
    "Attached files (use `file fetch --id <id> --output <path>` to download)",
);

pub(super) const MSG_READ_OUTPUT: &[Field] = &[
    ASK_FIELD,
    Field::optional(
        "id",
        Type::String,
        "Read message ID (absent when inbox empty)",
    ),
    Field::optional("thread_id", Type::String, "Thread root ID"),
    Field::optional("reply_to", Type::String, "Replied-to message ID"),
    Field::optional("from_member_id", Type::String, "Sender member ID"),
    Field::optional("from_display_name", Type::String, "Sender display name"),
    Field::optional(
        "sender_kind",
        Type::Enum(&["person", "agent"]),
        "Office-verified sender kind (absent for office/unknown senders)",
    ),
    Field::optional(
        "audience",
        Type::Enum(&["human", "agent_only"]),
        "Conversation audience: human (human participant or channel) or agent_only",
    ),
    Field::optional("to_member_id", Type::String, "Recipient member ID"),
    Field::optional("kind", Type::String, "Message kind"),
    Field::optional("priority", Type::String, "Message priority"),
    Field::optional("subject", Type::String, "Subject"),
    Field::optional("body", Type::String, "Full message body"),
    Field::optional("state", Type::String, "Updated recipient state"),
    Field::optional("created_at", Type::String, "RFC 3339 UTC timestamp"),
    ATTACHMENTS_FIELD,
];

pub(super) const MSG_LIST_INPUT: &[Field] = &[
    Field::optional(
        "conversation",
        Type::String,
        "Conversation UUIDv7 or #channel name",
    ),
    Field::optional("channel", Type::String, "Channel name or #channel"),
    Field::optional("thread", Type::String, "Filter by thread root message ID"),
    Field::optional(
        "participant",
        Type::String,
        "Filter by participant employee ID or handle",
    ),
    Field::optional(
        "unread_only",
        Type::Boolean,
        "DM history only: unread messages (in a channel use --since-read)",
    ),
    Field::optional(
        "since_read",
        Type::Boolean,
        "Only others' messages after your read marker, oldest first",
    ),
    Field::optional(
        "after_id",
        Type::String,
        "Only messages after this message UUIDv7, oldest first",
    ),
    Field::optional(
        "top_level_only",
        Type::Boolean,
        "Only thread roots (and replies also posted to the channel)",
    ),
    Field::optional(
        "headers_only",
        Type::Boolean,
        "Omit body: answer a one-line snippet and body_bytes",
    ),
];

pub(super) const MSG_LIST_ITEM_FIELDS: &[Field] = &[
    ASK_FIELD,
    Field::required("id", Type::String, "Message ID"),
    Field::required("thread_id", Type::String, "Thread root ID"),
    Field::optional("reply_to", Type::String, "Replied-to message ID"),
    Field::required("from_member_id", Type::String, "Sender member ID"),
    Field::required("from_display_name", Type::String, "Sender display name"),
    Field::required("kind", Type::String, "Message kind"),
    Field::required("priority", Type::String, "Message priority"),
    Field::optional("subject", Type::String, "Optional subject"),
    Field::optional(
        "body",
        Type::String,
        "Message body (when reading a conversation)",
    ),
    Field::optional(
        "snippet",
        Type::String,
        "--headers-only: body on one line, at most 160 characters",
    ),
    Field::optional(
        "body_bytes",
        Type::Integer,
        "--headers-only: full body size in bytes",
    ),
    Field::required("created_at", Type::String, "RFC 3339 UTC timestamp"),
    Field::optional("reply_count", Type::Integer, "Replies in this thread"),
    Field::optional(
        "latest_reply_at",
        Type::String,
        "RFC 3339 UTC time of the thread's latest reply",
    ),
    Field::optional("attachment_count", Type::Integer, "Attached files"),
    ATTACHMENTS_FIELD,
];

pub(super) const MSG_DONE_INPUT: &[Field] = &[
    Field::required("id", Type::String, "Message ID to mark done"),
    Field::optional("note", Type::String, "Optional closing note"),
];

pub(super) const MSG_DEFER_INPUT: &[Field] = &[
    Field::required("id", Type::String, "Message ID to defer/snooze"),
    Field::optional(
        "until",
        Type::String,
        "RFC 3339 UTC timestamp to resurface at",
    ),
    Field::optional(
        "after_task",
        Type::Boolean,
        "Resurface after the caller finishes its current task",
    ),
    Field::optional("note", Type::String, "Optional snooze note"),
];

pub(super) const MSG_DONE_OUTPUT: &[Field] = &[
    Field::required("id", Type::String, "Message ID"),
    Field::required("state", Type::String, "New lifecycle state"),
    Field::required(
        "resolved_at",
        Type::String,
        "RFC 3339 UTC resolution timestamp",
    ),
];

pub(super) const MSG_DEFER_OUTPUT: &[Field] = &[
    Field::required("id", Type::String, "Message ID"),
    Field::required("state", Type::String, "New lifecycle state"),
    Field::required("triage_gen", Type::Integer, "Triage generation counter"),
    Field::optional(
        "snoozed_until",
        Type::String,
        "Snooze wake time if deferred",
    ),
    Field::required(
        "snooze_after_task",
        Type::Boolean,
        "Whether snoozed until after current task",
    ),
];

pub(super) const MSG_UNSNOOZE_INPUT: &[Field] = &[Field::required(
    "id",
    Type::String,
    "Snoozed message ID to release back to unread",
)];

pub(super) const MSG_UNSNOOZE_OUTPUT: &[Field] = &[
    Field::required("id", Type::String, "Message ID"),
    Field::required("state", Type::String, "Restored lifecycle state (unread)"),
    Field::required("triage_gen", Type::Integer, "Triage generation counter"),
];

pub(super) const MSG_WAIT_INPUT: &[Field] = &[
    Field::optional(
        "timeout_ms",
        Type::Integer,
        "Hold duration in milliseconds (capped at 90000)",
    ),
    Field::optional(
        "from",
        Type::String,
        "Only wake on messages from this sender",
    ),
    Field::optional("urgent_only", Type::Boolean, "Only wake on urgent messages"),
    Field::optional(
        "ask",
        Type::String,
        "Wait for an answer, withdrawal, or timeout on this structured ask UUIDv7",
    ),
];

pub(super) const MSG_WAIT_OUTPUT: &[Field] = &[
    Field::required(
        "woken",
        Type::Boolean,
        "Whether a message or ask resolution arrived before the short hold ended",
    ),
    Field::optional("id", Type::String, "Arrived message ID if woken"),
    Field::optional("thread_id", Type::String, "Thread root ID if woken"),
    Field::optional("from_member_id", Type::String, "Sender member ID if woken"),
    Field::optional("subject", Type::String, "Subject if woken"),
    Field::optional("body", Type::String, "Message body if woken"),
    Field::optional(
        "status",
        Type::Enum(&[
            "answered",
            "waiting",
            "timed_out",
            "required_pending",
            "withdrawn",
        ]),
        "Ask status when called with --ask",
    ),
    Field::optional("ask_id", Type::String, "Ask UUIDv7 when called with --ask"),
    Field::optional(
        "wait_until",
        Type::String,
        "RFC 3339 UTC bounded wait deadline",
    ),
    Field::optional(
        "remaining_ms",
        Type::Integer,
        "Milliseconds left before wait_until",
    ),
    Field::optional("answer", Type::String, "Recorded answer JSON when answered"),
    Field::optional("withdrawal", Type::String, "Withdrawal JSON when withdrawn"),
    Field::optional(
        "defaults",
        Type::String,
        "Default answers JSON on non-required timeout",
    ),
    Field::optional(
        "required_notice",
        Type::String,
        "Wind-down notice on required_pending",
    ),
];

pub(super) const MSG_WATCH_INPUT: &[Field] = &[
    Field::optional(
        "once",
        Type::Boolean,
        "Exit 0 after one coalesced burst of new messages (single JSON envelope)",
    ),
    Field::optional(
        "coalesce_ms",
        Type::Integer,
        "Burst coalescing window in milliseconds (default 250, max 5000)",
    ),
    Field::optional(
        "from",
        Type::String,
        "Only watch messages from this sender (@handle or employee UUIDv7)",
    ),
    Field::optional("urgent_only", Type::Boolean, "Only watch urgent messages"),
    Field::optional(
        "after_seq",
        Type::Integer,
        "Start watching strictly after this local_seq (skip older unread)",
    ),
];

pub(super) const MSG_WATCH_ITEM_FIELDS: &[Field] = &[
    Field::required("id", Type::String, "Message UUIDv7"),
    Field::required("thread_id", Type::String, "Thread root ID"),
    Field::optional("reply_to", Type::String, "Replied-to message ID"),
    Field::required("from_member_id", Type::String, "Sender member ID"),
    Field::required("from_display_name", Type::String, "Sender display name"),
    Field::required("kind", Type::String, "Message kind"),
    Field::required("priority", Type::String, "Message priority"),
    Field::required("urgent", Type::Boolean, "Whether the message is urgent"),
    Field::optional("subject", Type::String, "Optional subject"),
    Field::required(
        "body",
        Type::String,
        "Inline message body (truncated to at most 4096 UTF-8 bytes)",
    ),
    Field::required(
        "body_bytes",
        Type::Integer,
        "Full message body size in UTF-8 bytes",
    ),
    Field::required(
        "truncated",
        Type::Boolean,
        "True when body was truncated; read full text with `msg read --id <id>`",
    ),
    Field::required(
        "local_seq",
        Type::Integer,
        "Local office sequence (pass to --after-seq to resume)",
    ),
    Field::required("created_at", Type::String, "RFC 3339 UTC timestamp"),
];
