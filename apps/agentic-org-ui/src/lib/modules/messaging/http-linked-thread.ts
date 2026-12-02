import { asNum, asRec } from '$lib/platform/http/decode';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import { chatThreadRootId } from '$lib/proto-chat';
import type { LinkedChatThread } from './api';
import { readChatMessagesPage } from './http-dispatch';
import type { ChatRefusal } from './types';

export function isLinkedRoot(raw: unknown, thread: LinkedChatThread): boolean {
	const message = asRec(raw);
	return (
		message?.id === thread.rootId &&
		message.conversation_id === thread.conversationId &&
		chatThreadRootId(message) === undefined
	);
}

function isLinkedReply(raw: unknown, thread: LinkedChatThread): boolean {
	const message = asRec(raw);
	return (
		message?.conversation_id === thread.conversationId &&
		chatThreadRootId(message) === thread.rootId
	);
}

export function isLinkedAnchor(raw: unknown, thread: LinkedChatThread): boolean {
	return (
		asRec(raw)?.id === thread.messageId && (isLinkedReply(raw, thread) || isLinkedRoot(raw, thread))
	);
}

export async function linkedThreadMessages(
	http: GatewayHttpTransport,
	url: string,
	thread: LinkedChatThread,
	ensureActive: () => void,
	signal?: AbortSignal
): Promise<unknown[] | undefined> {
	let cursor: number | undefined;
	let newest: unknown[] | undefined;
	let anchor: unknown;
	for (;;) {
		ensureActive();
		const page = await readChatMessagesPage(
			http,
			url,
			{
				conversation: thread.conversationId,
				thread_id: thread.rootId,
				limit: 100,
				...(cursor === undefined ? {} : { cursor })
			},
			'The linked thread could not be loaded.',
			signal
		);
		if (!page) return undefined;
		const { messages, nextCursor } = page;
		const root = messages.find((message) => isLinkedRoot(message, thread));
		const replies = messages.filter((raw) => isLinkedReply(raw, thread));
		newest ??= replies;
		if (thread.messageId) anchor ??= replies.find((raw) => asRec(raw)?.id === thread.messageId);
		// Retain the newest page and any explicitly linked older reply as we seek the root.
		if (root) return [root, ...(anchor && !newest.includes(anchor) ? [anchor] : []), ...newest];
		if (nextCursor === undefined) return [];
		const next = asNum(nextCursor);
		if (
			next === undefined ||
			!Number.isSafeInteger(next) ||
			next <= 0 ||
			(cursor !== undefined && next >= cursor)
		)
			throw {
				source: 'api',
				code: 'unavailable',
				message: 'The linked thread could not be loaded.'
			} satisfies ChatRefusal;
		cursor = next;
	}
}
