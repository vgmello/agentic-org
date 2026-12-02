import { asNum, asRec, asStr } from '$lib/platform/http/decode';
import {
	isRefusalStatus,
	unwrapGatewayResult,
	type GatewayHttpTransport
} from '$lib/platform/http/gateway-errors';
import { chatThreadRootId } from '$lib/proto-chat';
import { mapMessage } from './http-wire';
import type { LinkedChatThread } from './types';

const PAGE_LIMIT = 100;
const lookupError = 'Could not open this message. Try again.';

/** Resolve an older message-only URL through the caller-authorized conversation history. */
export async function resolveChatMessageLink(
	http: Pick<GatewayHttpTransport, 'submit'>,
	organizationId: string,
	messageId: string,
	signal: AbortSignal,
	onConversationDenied?: (id: string) => void
): Promise<LinkedChatThread | undefined> {
	if (!messageId || messageId.length > 128 || messageId.trim() !== messageId) return;
	const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/chat/messages/list`;
	const read = async (
		target: { thread_id: string } | { conversation: string; cursor?: number },
		limit: number
	) => {
		signal.throwIfAborted();
		const body = { ...target, limit, headers_only: true };
		// Only a conversation page reports its refusal as a denial, which then outlives a cancel.
		const reply = await http.submit(
			path,
			body,
			signal,
			'conversation' in target ? { retainRefusalOnCancel: true } : undefined
		);
		const denied = isRefusalStatus(reply.status);
		if (denied && 'conversation' in target) onConversationDenied?.(target.conversation);
		signal.throwIfAborted();
		if (denied) return;
		const result = unwrapGatewayResult(reply, lookupError);
		const conversationId = asStr(result.conversation_id);
		if (!conversationId || !Array.isArray(result.messages)) throw new Error(lookupError);
		const cursor = asNum(result.next_cursor);
		if (result.next_cursor !== undefined && cursor === undefined) throw new Error(lookupError);
		return { conversationId, messages: result.messages, cursor };
	};

	// With no conversation supplied, the Office resolves thread_id as a message ID and checks
	// that the caller may read its conversation before returning any result.
	const probe = await read({ thread_id: messageId }, 1);
	if (!probe) return;
	const { conversationId } = probe;
	if (
		probe.messages.some((value) => {
			const row = asRec(value);
			return (
				row !== undefined &&
				asStr(row.conversation_id) === conversationId &&
				(chatThreadRootId(row) ?? row.id) === messageId
			);
		})
	) {
		return { conversationId, rootId: messageId, messageId };
	}

	// A reply ID resolves its conversation but returns no rows for that thread_id. Page only
	// the authorized conversation's headers until the requested reply supplies its root.
	let cursor: number | undefined;
	while (true) {
		const page = await read(
			cursor === undefined
				? { conversation: conversationId }
				: { conversation: conversationId, cursor },
			PAGE_LIMIT
		);
		if (!page) return;
		if (page.conversationId !== conversationId) throw new Error(lookupError);
		const raw = page.messages.find((value) => asStr(asRec(value)?.id) === messageId);
		if (raw) {
			const message = mapMessage(raw, conversationId, new Set())?.message;
			if (message?.conversation_id !== conversationId) throw new Error(lookupError);
			return { conversationId, rootId: message.thread_root_id ?? messageId, messageId };
		}
		const next = page.cursor;
		if (next === undefined) return;
		if (!Number.isSafeInteger(next) || next <= 0 || (cursor !== undefined && next >= cursor)) {
			throw new Error(lookupError);
		}
		cursor = next;
	}
}
