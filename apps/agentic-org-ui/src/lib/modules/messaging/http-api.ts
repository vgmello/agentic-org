import { asNum, asRec, asStr, type Rec } from '$lib/platform/http/decode';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import type { ChatApi, LinkedChatThread } from './api';
import {
	CALL_HANDLERS,
	collectMessages,
	forgetConversation,
	mergeConversations,
	readChatMessagesPage,
	safeRead,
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

function conversationListingIds(result: Rec): Set<string> {
	const ids = new Set<string>();
	// The Office contract is an unpaginated inventory. Unrecognized or broken shapes
	// cannot establish that an earlier conversation was withdrawn.
	if (Array.isArray(result.conversations) && Object.keys(result).length === 1) {
		for (const entry of result.conversations) {
			const record = asRec(entry);
			const id = asStr(record?.id);
			const kind = record?.kind;
			if (
				!id ||
				id.trim() !== id ||
				ids.has(id) ||
				(kind !== undefined && kind !== 'dm' && kind !== 'group_dm' && kind !== 'channel')
			)
				break;
			ids.add(id);
		}
		if (ids.size === result.conversations.length) return ids;
	}
	throw {
		source: 'api',
		code: 'unavailable',
		message: 'Conversations could not be loaded.'
	} satisfies ChatRefusal;
}

function readError(err: unknown, fallback: string): string {
	return asStr(asRec(err)?.message) || fallback;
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

function isLinkedReply(raw: unknown, thread: LinkedChatThread): boolean {
	const message = asRec(raw);
	return (
		message?.conversation_id === thread.conversationId &&
		message.thread_id === thread.rootId &&
		message.id !== thread.rootId
	);
}

function isLinkedAnchor(raw: unknown, thread: LinkedChatThread): boolean {
	return (
		asRec(raw)?.id === thread.messageId && (isLinkedReply(raw, thread) || isLinkedRoot(raw, thread))
	);
}

async function linkedThreadMessages(
	http: GatewayHttpTransport,
	url: string,
	thread: LinkedChatThread,
	signal?: AbortSignal
): Promise<unknown[] | undefined> {
	let cursor: number | undefined;
	let newest: unknown[] | undefined;
	let anchor: unknown;
	for (;;) {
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
				snapshotSeq: 0,
				listing: { seq: 0, ids: new Set() },
				deniedThrough: new Map(),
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
			linkedThread?: LinkedChatThread,
			onConversationDenied?: (id: string) => void,
			knownConversationIds?: readonly string[]
		): Promise<ChatSnapshot> {
			const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}/chat`;
			const cache = cacheFor(organizationId);
			const seq = ++cache.snapshotSeq;
			const denied = new Set<string>();
			const notifyDenial = (id: string) => {
				if (denied.has(id)) return;
				denied.add(id);
				onConversationDenied?.(id);
			};
			let superseded = false;
			const ensureCurrent = () => {
				signal?.throwIfAborted();
				if (seq >= cache.listing.seq) return;
				if (!superseded) {
					superseded = true;
					// A delivery status read can observe the newer listing without a UI callback.
					for (const id of knownConversationIds ?? []) {
						if (!cache.listing.ids.has(id)) notifyDenial(id);
					}
				}
				throw {
					source: 'api',
					code: 'unavailable',
					message: 'Conversations changed. Try again.'
				} satisfies ChatRefusal;
			};
			const [convRes, chanRes] = await Promise.all([
				safeRead(http, `${base}/conversations`, 'Conversations could not be loaded.', signal),
				safeRead(http, `${base}/channels`, 'Channels could not be loaded.', signal).catch((err) => {
					if (signal?.aborted) throw err;
					return { channels: [] };
				})
			]);
			ensureCurrent();
			const listedIds = conversationListingIds(convRes);
			const { conversations, joinedIds, readAt, lastReadByConv, pinnedIds } = mergeConversations(
				convRes,
				chanRes
			);
			const withdrawConversation = (id: string) => {
				if (denied.has(id)) return;
				listedIds.delete(id);
				delete readAt[id];
				forgetConversation(cache, id);
				notifyDenial(id);
			};
			const denyMessageRead = (id: string) => {
				signal?.throwIfAborted();
				// Listing access doesn't supersede a later scoped denial of message history.
				cache.deniedThrough.set(id, cache.snapshotSeq);
				cache.listing.ids.delete(id);
				withdrawConversation(id);
			};
			const priorIds = new Set([...cache.listing.ids, ...(knownConversationIds ?? [])]);
			const candidateIds = new Set([...priorIds, ...listedIds]);
			const reconcileDenialFences = () => {
				for (const [id, through] of cache.deniedThrough) {
					if (seq > through) cache.deniedThrough.delete(id);
					else if (candidateIds.has(id)) withdrawConversation(id);
				}
			};
			cache.listing = { seq, ids: listedIds };
			reconcileDenialFences();
			for (const id of priorIds) {
				if (!listedIds.has(id)) withdrawConversation(id);
			}
			const messagePath = `${base}/messages/list`;
			let linkedThreadError: ChatSnapshot['linkedThreadError'];
			const failed = new Map<string, string>();
			let failure: unknown;
			const reads = await Promise.allSettled(
				joinedIds
					.filter((id) => !denied.has(id))
					.map(async (convId) => {
						let items: unknown[] = [];
						try {
							const page = await readChatMessagesPage(
								http,
								messagePath,
								{ conversation: convId, limit: 100 },
								'Messages could not be loaded.',
								signal
							);
							if (page) items = page.messages;
							else denyMessageRead(convId);
						} catch (err) {
							ensureCurrent();
							failure ??= err;
							failed.set(convId, readError(err, 'Messages could not be loaded.'));
						}
						if (
							linkedThread?.conversationId === convId &&
							!denied.has(convId) &&
							(!items.some((message) => isLinkedRoot(message, linkedThread)) ||
								(linkedThread.messageId &&
									!items.some((message) => isLinkedAnchor(message, linkedThread))))
						) {
							try {
								const extra = await linkedThreadMessages(http, messagePath, linkedThread, signal);
								if (extra === undefined) {
									denyMessageRead(convId);
								} else {
									const seen = new Set(items.map((message) => asRec(message)?.id));
									items = [...extra.filter((message) => !seen.has(asRec(message)?.id)), ...items];
								}
							} catch (err) {
								ensureCurrent();
								linkedThreadError = {
									...linkedThread,
									message: readError(err, 'The linked thread could not be loaded.')
								};
							}
						}
						return { convId, items };
					})
			);
			ensureCurrent();
			reconcileDenialFences();
			for (const id of denied) failed.delete(id);
			if (!linkedThread && failure) throw failure;
			const lists = reads.map((read) => {
				if (read.status === 'rejected') throw read.reason;
				return read.value;
			});
			if (linkedThread && denied.has(linkedThread.conversationId)) linkedThreadError = undefined;
			const { messages, maxSeq, directory } = collectMessages(
				lists.filter(({ convId }) => !denied.has(convId)),
				cache,
				pinnedIds,
				lastReadByConv,
				readAt,
				failed
			);
			return {
				state: {
					seq: maxSeq,
					conversations: conversations.filter(({ id }) => !denied.has(id)),
					messages,
					mutes: [...cache.mutes.values()],
					read_at: readAt,
					presence: {},
					typing: [],
					applied: Object.fromEntries(cache.applied)
				},
				sample: false,
				office_running: true,
				listedConversationIds: [...listedIds],
				...optField('directory', directory),
				...optField('linkedThreadError', linkedThreadError),
				...(failed.size ? { historyErrors: Object.fromEntries(failed) } : {})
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
