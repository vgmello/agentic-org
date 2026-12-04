import { appSession } from '$lib/platform/auth/app-session.svelte';
import { viewerMemberId } from '$lib/platform/auth/viewer-member';
import type { OrgSnapshot } from '$lib/proto';
import {
	chatContext,
	type ChatMessage,
	type ChatSnapshot,
	type LinkedChatThread
} from '$lib/modules/messaging';
import type { ChatAccepted, PendingMessage } from '../../types';

/**
 * Keeps the previous messages, read marker and senders of each listed conversation whose history
 * read failed in `next`. The linked thread's messages are not kept when `next` read that thread
 * without error, and are kept when only the read of that thread failed. A conversation `next` no
 * longer lists is never kept.
 */
export function retainChatHistory(
	previous: ChatSnapshot | undefined,
	next: ChatSnapshot,
	thread?: LinkedChatThread
): ChatSnapshot {
	const errors = next.historyErrors ?? {};
	const threadFailed =
		thread !== undefined &&
		next.linkedThreadError?.conversationId === thread.conversationId &&
		next.linkedThreadError.rootId === thread.rootId;
	if (!previous || (!next.historyErrors && !threadFailed)) return next;
	const { state } = next;
	const visible = new Set(state.conversations.map(({ id }) => id));
	const fresh = new Set(state.messages.map(({ id }) => id));
	const carried = previous.state.messages.filter((message) => {
		const id = message.conversation_id;
		if (!visible.has(id) || fresh.has(message.id)) return false;
		const inThread =
			thread?.conversationId === id && (message.thread_root_id ?? message.id) === thread.rootId;
		if (!Object.hasOwn(errors, id)) return threadFailed && inThread;
		return next.linkedThreadError || !inThread;
	});
	const readAt = { ...state.read_at };
	for (const id of Object.keys(errors)) {
		if (visible.has(id) && !readAt[id] && previous.state.read_at[id])
			readAt[id] = previous.state.read_at[id];
	}
	const carriedSenders = new Set(carried.map((message) => message.from));
	const directory = new Map((next.directory ?? []).map((member) => [member.id, member]));
	for (const member of previous.directory ?? []) {
		if (carriedSenders.has(member.id) && !directory.has(member.id))
			directory.set(member.id, member);
	}
	return {
		...next,
		directory: [...directory.values()],
		state: {
			...state,
			seq: Math.max(state.seq, previous.state.seq),
			messages: [...carried, ...state.messages],
			read_at: readAt
		}
	};
}

/** Removes every trace of a withdrawn conversation from a snapshot. */
export function removeChatConversation(snapshot: ChatSnapshot, id: string): ChatSnapshot {
	const state = snapshot.state;
	const readAt = { ...state.read_at };
	delete readAt[id];
	const historyErrors = { ...snapshot.historyErrors };
	delete historyErrors[id];
	return {
		...snapshot,
		listedConversationIds: snapshot.listedConversationIds?.filter((item) => item !== id),
		historyErrors,
		linkedThreadError:
			snapshot.linkedThreadError?.conversationId === id ? undefined : snapshot.linkedThreadError,
		state: {
			...state,
			conversations: state.conversations.filter((item) => item.id !== id),
			messages: state.messages.filter((item) => item.conversation_id !== id),
			mutes: state.mutes.filter((item) => item.conversation_id !== id),
			typing: state.typing.filter((item) => item.conversation_id !== id),
			read_at: readAt,
			applied: Object.fromEntries(
				Object.entries(state.applied).filter(([, receipt]) => receipt.conversation_id !== id)
			)
		}
	};
}

/** Drops the pending rows whose server copy (same command id) is now in the snapshot; nothing else removes them. */
export function settlePending(
	pending: PendingMessage[],
	messages: readonly { id: string }[]
): PendingMessage[] {
	const ids = new Set(messages.map((m) => m.id));
	const kept = pending.filter((p) => !ids.has(p.delivered_id ?? p.change_id));
	return kept.length === pending.length ? pending : kept;
}

/** Reconciles an accepted send silently into the live snapshot by canonical message id without waiting for a reload. */
export function reconcileAcceptedMessage(
	snapshot: ChatSnapshot,
	p: PendingMessage,
	accepted: ChatAccepted,
	authorId: string,
	now: string
): ChatSnapshot {
	const id = accepted.id ?? p.change_id;
	if (snapshot.state.messages.some((m) => m.id === id)) return snapshot;
	const conversationId = accepted.conversation_id ?? p.conversation_id;
	const createdAt = p.created_at ?? now;
	const message: ChatMessage = {
		id,
		conversation_id: conversationId,
		thread_root_id: p.thread_root_id,
		also_in_channel: p.also_in_channel,
		from: authorId,
		kind: 'msg',
		body: p.body,
		created_at: createdAt,
		attachments: p.attachments,
		...(p.attachment_meta?.length ? { attachment_meta: p.attachment_meta } : {})
	};
	const prevRead = snapshot.state.read_at[conversationId];
	const readAt =
		!prevRead || createdAt > prevRead
			? { ...snapshot.state.read_at, [conversationId]: createdAt }
			: snapshot.state.read_at;
	return {
		...snapshot,
		state: {
			...snapshot.state,
			messages: [...snapshot.state.messages, message],
			read_at: readAt
		}
	};
}

/** Chat as the signed-in member sees it (TASK-419): owner-only reading applies only when that member is the owner. */
export const viewerChatContext = (
	organizationId: string,
	snapshot: OrgSnapshot,
	now: string,
	directory: ChatSnapshot['directory']
) =>
	chatContext(snapshot, {
		now,
		directory,
		// An unknown viewer reads as nobody, never as the owner.
		actor: viewerMemberId(appSession.state, organizationId, snapshot) ?? ''
	});
