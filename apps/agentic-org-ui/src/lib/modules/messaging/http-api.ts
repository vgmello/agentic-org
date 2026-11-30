import { asNum, asRec } from '$lib/platform/http/decode';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import type { ChatApi, LinkedChatThread } from './api';
import {
	CALL_HANDLERS,
	collectMessages,
	mergeConversations,
	safeRead,
	safeSubmit,
	type CacheState,
	type DispatchContext
} from './http-dispatch';
import { optField } from './http-wire';
import type { ChatAccepted, ChatCall, ChatCallStatus, ChatRefusal, ChatSnapshot } from './types';

export interface HttpChatApiOptions {
	http: GatewayHttpTransport;
	subscribe?: (organizationId: string, listener: () => void) => () => void;
	viewerId?: (organizationId: string) => string | undefined;
}

function isLinkedRoot(raw: unknown, thread: LinkedChatThread): boolean {
	const message = asRec(raw);
	return (
		message?.id === thread.rootId &&
		message.conversation_id === thread.conversationId &&
		!message.reply_to &&
		(!message.thread_id || message.thread_id === thread.rootId)
	);
}

async function linkedThreadMessages(
	http: GatewayHttpTransport,
	url: string,
	thread: LinkedChatThread,
	signal?: AbortSignal
): Promise<unknown[]> {
	let cursor: number | undefined;
	let newest: unknown[] | undefined;
	for (;;) {
		const page = await safeSubmit(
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
		const messages: unknown[] = Array.isArray(page.messages) ? page.messages : [];
		const root = messages.find((message) => isLinkedRoot(message, thread));
		newest ??= messages.filter((raw) => {
			const message = asRec(raw);
			return (
				message?.conversation_id === thread.conversationId &&
				message.thread_id === thread.rootId &&
				message.id !== thread.rootId
			);
		});
		// Keep the newest replies and find the root even when it predates a full page of replies.
		if (root) return [root, ...newest];
		const next = asNum(page.next_cursor);
		if (
			next === undefined ||
			!Number.isSafeInteger(next) ||
			next <= 0 ||
			(cursor !== undefined && next >= cursor)
		)
			return [];
		cursor = next;
	}
}

/**
 * Production HTTP adapter for Chat (`/api/v1/organizations/{org}/chat/*`).
 * Fails closed on gateway refusal or malformed envelopes and never falls back to browser mocks.
 */
export function createHttpChatApi({ http, subscribe, viewerId }: HttpChatApiOptions): ChatApi {
	const caches = new Map<string, CacheState>();
	const localListeners = new Map<string, Set<() => void>>();

	function cacheFor(orgId: string): CacheState {
		let state = caches.get(orgId);
		if (!state) {
			state = {
				reactions: new Map(),
				lastMessageByConv: new Map(),
				applied: new Map(),
				mutes: new Map()
			};
			caches.set(orgId, state);
		}
		return state;
	}

	function notifyLocal(orgId: string) {
		for (const listener of localListeners.get(orgId) ?? []) listener();
	}

	return Object.freeze({
		async snapshot(
			organizationId: string,
			signal?: AbortSignal,
			linkedThread?: LinkedChatThread
		): Promise<ChatSnapshot> {
			const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}/chat`;
			const [convRes, chanRes] = await Promise.all([
				safeRead(http, `${base}/conversations`, 'Conversations could not be loaded.', signal),
				safeRead(http, `${base}/channels`, 'Channels could not be loaded.', signal).catch((err) => {
					if (signal?.aborted) throw err;
					return { channels: [] };
				})
			]);
			if (signal?.aborted) {
				throw signal.reason ?? new DOMException('Aborted', 'AbortError');
			}
			const { conversations, joinedIds, readAt, lastReadByConv, pinnedIds } = mergeConversations(
				convRes,
				chanRes
			);
			const lists = await Promise.all(
				joinedIds.map((convId) =>
					safeSubmit(
						http,
						`${base}/messages/list`,
						{ conversation: convId, limit: 100 },
						'Messages could not be loaded.',
						signal
					).then((res) => ({ convId, items: Array.isArray(res.messages) ? res.messages : [] }))
				)
			);
			const linked =
				linkedThread && lists.find(({ convId }) => convId === linkedThread.conversationId);
			if (
				linkedThread &&
				linked &&
				!linked.items.some((message) => isLinkedRoot(message, linkedThread))
			) {
				const extra = await linkedThreadMessages(
					http,
					`${base}/messages/list`,
					linkedThread,
					signal
				).catch((err) => {
					if (signal?.aborted) throw err;
					return [];
				});
				const seen = new Set(linked.items.map((message) => asRec(message)?.id));
				linked.items = [
					...extra.filter((message) => !seen.has(asRec(message)?.id)),
					...linked.items
				];
			}
			const cache = cacheFor(organizationId);
			const { messages, maxSeq, directory } = collectMessages(
				lists,
				cache,
				pinnedIds,
				lastReadByConv,
				readAt
			);
			return {
				state: {
					seq: maxSeq,
					conversations,
					messages,
					mutes: [...cache.mutes.values()],
					read_at: readAt,
					presence: {},
					typing: [],
					applied: Object.fromEntries(cache.applied)
				},
				sample: false,
				office_running: true,
				...optField('directory', directory)
			};
		},

		async command(organizationId: string, call: ChatCall): Promise<ChatAccepted> {
			const handler = CALL_HANDLERS[call.method] as
				((ctx: DispatchContext, c: ChatCall) => Promise<ChatAccepted>) | undefined;
			if (!handler) {
				throw {
					source: 'api',
					code: 'unavailable',
					message: 'This chat action is not available over the browser gateway yet.'
				} satisfies ChatRefusal;
			}
			const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}/chat`;
			const cache = cacheFor(organizationId);
			const accepted = await handler(
				{ base, http, cache, viewerId: viewerId?.(organizationId) },
				call
			);
			cache.applied.set(call.change_id, accepted);
			notifyLocal(organizationId);
			return accepted;
		},

		async status(organizationId: string, changeId: string): Promise<ChatCallStatus> {
			const cached = cacheFor(organizationId).applied.get(changeId);
			if (cached) return { state: 'applied', accepted: cached };
			const snap = await this.snapshot(organizationId);
			const found = snap.state.messages.find((m) => m.id === changeId);
			return found
				? { state: 'applied', accepted: { id: found.id, conversation_id: found.conversation_id } }
				: { state: 'not_found' };
		},

		subscribe(organizationId: string, listener: () => void): () => void {
			let set = localListeners.get(organizationId);
			if (!set) {
				set = new Set();
				localListeners.set(organizationId, set);
			}
			set.add(listener);
			const stopStream = subscribe?.(organizationId, listener) ?? (() => {});
			return () => {
				set?.delete(listener);
				stopStream();
			};
		}
	});
}
