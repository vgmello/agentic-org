import type {
	ChatMessage,
	ChatSnapshot,
	ChatState,
	LinkedChatThread
} from '$lib/modules/messaging';
import { linkedThreadIn } from '../../helpers';

/** The root a thread link names, when the loaded state holds it as a root in that conversation. */
export function findChatThreadRoot(
	state: ChatState | undefined,
	conversation: string | undefined,
	root: string | undefined
): ChatMessage | undefined {
	if (!conversation || !root) return undefined;
	return state?.messages.find(
		(message) =>
			message.id === root && message.conversation_id === conversation && !message.thread_root_id
	);
}

/** Whether the loaded state lacks the linked thread's root or the reply the link anchors. */
export function needsLinkedThread(
	state: ChatState,
	root: ChatMessage | undefined,
	thread: LinkedChatThread | undefined
): boolean {
	if (!thread) return false;
	if (!root) return true;
	const messageId = thread.messageId;
	return Boolean(
		messageId &&
		messageId !== root.id &&
		!state.messages.some(
			(message) =>
				message.id === messageId &&
				message.conversation_id === thread.conversationId &&
				message.thread_root_id === thread.rootId
		)
	);
}

/** The linked-thread load error for exactly the thread and anchor in `search`, if any. */
export function linkedThreadErrorFor(
	error: ChatSnapshot['linkedThreadError'],
	search: string
): string | undefined {
	const thread = linkedThreadIn(search);
	return thread &&
		error?.conversationId === thread.conversationId &&
		error.rootId === thread.rootId &&
		error.messageId === thread.messageId
		? error.message
		: undefined;
}
