// Hand-written mirror of the parts of `org_proto::chat` (crates/org-proto/src/chat.rs) that more than
// one module reads. Each module still decodes its own wire shapes; the shared contract rules live here.

const text = (value: unknown): string | undefined =>
	typeof value === 'string' && value ? value : undefined;

/**
 * The thread root of an Office chat message on the wire, or `undefined` when the message starts its
 * own thread.
 *
 * `ChatMessageView` and `ChatInboxItem` always carry `thread_id`: the thread root's ID, or the
 * message's own ID when it has no root (`org-office` `messaging/features/{messages,inbox}.rs`).
 * `reply_to` only names the replied-to message; the Office files a reply under that message's own
 * thread root (`send.rs`), so `reply_to` never overrides `thread_id`. A message without a
 * `thread_id` is not Office data; it is filed under the message it replies to.
 */
export function chatThreadRootId(message: Readonly<Record<string, unknown>>): string | undefined {
	const root = text(message.thread_id) ?? text(message.reply_to);
	return root === message.id ? undefined : root;
}

/** A position in an office's messaging log (`org_proto::chat::MessagingPosition`), valid only within `incarnation`. */
export interface MessagingPosition {
	incarnation: string;
	seq: number;
}
