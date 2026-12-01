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
import { resolveChatMessageLink } from './http-message-link';
import { optField } from './http-wire';
import type { ChatAccepted, ChatCall, ChatCallStatus, ChatRefusal, ChatSnapshot } from './types';

export interface HttpChatApiOptions {
	http: GatewayHttpTransport;
	subscribe?: (organizationId: string, listener: () => void) => () => void;
	viewerId?: (organizationId: string) => string | undefined;
	sessionGeneration?: () => number;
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

/**
 * Production HTTP adapter for Chat (`/api/v1/organizations/{org}/chat/*`).
 * Fails closed on gateway refusal or malformed envelopes and never falls back to browser mocks.
 */
export function createHttpChatApi({
	http,
	subscribe,
	viewerId,
	sessionGeneration = () => 0
}: HttpChatApiOptions): ChatApi &
	Required<Pick<ChatApi, 'resolveMessageLink' | 'subscribeConversationDenials'>> {
	function sessionScope(generation: number) {
		return {
			generation,
			caches: new Map<string, CacheState & { confirmedWithdrawals: Set<string> }>(),
			conversationDenials: new Map<string, Set<(id: string) => void>>()
		};
	}
	let scope = sessionScope(sessionGeneration());
	const localListeners = new Map<string, Set<() => void>>();

	function currentScope() {
		const generation = sessionGeneration();
		if (scope.generation !== generation) scope = sessionScope(generation);
		return scope;
	}

	function ensureSession(generation: number) {
		if (generation !== sessionGeneration())
			throw {
				source: 'api',
				code: 'unavailable',
				message: 'The Chat session changed.'
			} satisfies ChatRefusal;
	}

	function cacheFor(orgId: string) {
		const { caches } = currentScope();
		let state = caches.get(orgId);
		if (!state) {
			state = {
				snapshotSeq: 0,
				listing: { seq: 0, ids: new Set() },
				deniedThrough: new Map(),
				confirmedWithdrawals: new Set(),
				reactions: new Map(),
				lastMessageByConv: new Map(),
				applied: new Map(),
				mutes: new Map()
			};
			caches.set(orgId, state);
		}
		return state;
	}

	function scopedRead(organizationId: string, signal?: AbortSignal) {
		const { generation, conversationDenials } = currentScope();
		const cache = cacheFor(organizationId);
		const ensureActive = () => {
			signal?.throwIfAborted();
			ensureSession(generation);
		};
		const forget = (id: string) => forgetConversation(cache, id);
		const confirmWithdrawal = (id: string) => {
			ensureSession(generation);
			forget(id);
			if (cache.confirmedWithdrawals.has(id)) return;
			cache.confirmedWithdrawals.add(id);
			const listeners = conversationDenials.get(organizationId);
			for (const listener of [...(listeners ?? [])]) {
				ensureSession(generation);
				if (listeners?.has(listener)) listener(id);
			}
		};
		const denyMessageRead = (id: string) => {
			ensureSession(generation);
			// A listing cannot supersede a later scoped denial of message history.
			cache.deniedThrough.set(id, cache.snapshotSeq);
			cache.listing.ids.delete(id);
			confirmWithdrawal(id);
		};
		return { cache, ensureActive, forget, confirmWithdrawal, denyMessageRead };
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
			const { cache, ensureActive, forget, confirmWithdrawal, denyMessageRead } = scopedRead(
				organizationId,
				signal
			);
			const seq = ++cache.snapshotSeq;
			const denied = new Set<string>();
			const notifyDenial = (id: string) => {
				if (denied.has(id)) return;
				denied.add(id);
				if (!signal?.aborted) onConversationDenied?.(id);
			};
			let superseded = false;
			const ensureCurrent = () => {
				ensureActive();
				if (seq >= cache.listing.seq) return;
				if (!superseded) {
					superseded = true;
					// Honor the caller’s known IDs when a newer authoritative listing supersedes this one.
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
			const withdrawConversation = (id: string, clear = forget) => {
				if (denied.has(id)) return;
				listedIds.delete(id);
				delete readAt[id];
				clear(id);
				notifyDenial(id);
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
				if (!listedIds.has(id)) withdrawConversation(id, confirmWithdrawal);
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
						let historyAuthorized = false;
						try {
							const page = await readChatMessagesPage(
								http,
								messagePath,
								{ conversation: convId, limit: 100 },
								'Messages could not be loaded.',
								signal
							);
							if (page) {
								ensureActive();
								items = page.messages;
								historyAuthorized = true;
							} else {
								withdrawConversation(convId, denyMessageRead);
							}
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
								const extra = await linkedThreadMessages(
									http,
									messagePath,
									linkedThread,
									ensureActive,
									signal
								);
								if (extra === undefined) {
									withdrawConversation(convId, denyMessageRead);
								} else {
									ensureActive();
									historyAuthorized = true;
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
						return { convId, items, historyAuthorized };
					})
			);
			ensureCurrent();
			reconcileDenialFences();
			if (!linkedThread && failure) throw failure;
			const lists = reads.map((read) => {
				if (read.status === 'rejected') throw read.reason;
				return read.value;
			});
			// A new listing allows a retry. Only current authorized history restores access.
			const authorized = new Set(
				lists.filter(({ historyAuthorized }) => historyAuthorized).map(({ convId }) => convId)
			);
			for (const id of cache.confirmedWithdrawals) {
				if (candidateIds.has(id) && !authorized.has(id)) withdrawConversation(id);
			}
			for (const id of denied) failed.delete(id);
			if (linkedThread && denied.has(linkedThread.conversationId)) linkedThreadError = undefined;
			const { messages, maxSeq, directory } = collectMessages(
				lists.filter(({ convId }) => !denied.has(convId)),
				cache,
				pinnedIds,
				lastReadByConv,
				readAt,
				failed
			);
			for (const id of authorized) {
				if (!denied.has(id)) cache.confirmedWithdrawals.delete(id);
			}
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

		async resolveMessageLink(
			organizationId: string,
			messageId: string,
			signal: AbortSignal
		): Promise<LinkedChatThread | undefined> {
			const { ensureActive, denyMessageRead } = scopedRead(organizationId, signal);
			const link = await resolveChatMessageLink(
				{
					submit: (path, body, requestSignal) => {
						ensureActive();
						return http.submit(path, body, requestSignal);
					}
				},
				organizationId,
				messageId,
				signal,
				denyMessageRead
			);
			ensureActive();
			return link;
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
			const { generation } = currentScope();
			const cache = cacheFor(organizationId);
			const accepted = await handler(
				{ base, http, cache, viewerId: viewerId?.(organizationId) },
				call
			);
			ensureSession(generation);
			cache.applied.set(call.change_id, accepted);
			notifyLocal(organizationId);
			return accepted;
		},

		async status(organizationId: string, changeId: string): Promise<ChatCallStatus> {
			const cached = cacheFor(organizationId).applied.get(changeId);
			if (cached) return { state: 'applied', accepted: cached };
			const { generation } = currentScope();
			const snap = await this.snapshot(organizationId);
			ensureSession(generation);
			const found = snap.state.messages.find((m) => m.id === changeId);
			return found
				? { state: 'applied', accepted: { id: found.id, conversation_id: found.conversation_id } }
				: { state: 'not_found' };
		},

		subscribeConversationDenials(
			organizationId: string,
			listener: (id: string) => void
		): () => void {
			const { conversationDenials } = currentScope();
			let listeners = conversationDenials.get(organizationId);
			if (!listeners) {
				listeners = new Set();
				conversationDenials.set(organizationId, listeners);
			}
			listeners.add(listener);
			return () => {
				listeners.delete(listener);
				if (!listeners.size && conversationDenials.get(organizationId) === listeners)
					conversationDenials.delete(organizationId);
			};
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
