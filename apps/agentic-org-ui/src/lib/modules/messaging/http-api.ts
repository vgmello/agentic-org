import { asRec, asStr } from '$lib/platform/http/decode';
import { readFeedPositions, type FeedPositions } from '$lib/platform/http/event-cursor';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import type { ChatApi, LinkedChatThread } from './api';
import { ConversationAccessFence } from './conversation-access-fence';
import {
	CALL_HANDLERS,
	collectMessages,
	conversationListingIds,
	forgetConversation,
	mergeConversations,
	readChatMessagesPage,
	safeRead,
	type CacheState,
	type DispatchContext
} from './http-dispatch';
import { isLinkedAnchor, isLinkedRoot, linkedThreadMessages } from './http-linked-thread';
import { resolveChatMessageLink } from './http-message-link';
import { optField } from './http-wire';
import type { ChatAccepted, ChatCall, ChatCallStatus, ChatRefusal, ChatSnapshot } from './types';

export interface HttpChatApiOptions {
	http: GatewayHttpTransport;
	subscribe?: ChatApi['subscribe'];
	viewerId?: (organizationId: string) => string | undefined;
	sessionGeneration?: () => number;
}

const CONVERSATIONS_CHANGED: ChatRefusal = Object.freeze({
	source: 'api',
	code: 'unavailable',
	message: 'Conversations changed. Try again.'
});

function readError(err: unknown, fallback: string): string {
	return asStr(asRec(err)?.message) || fallback;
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
	Required<Pick<ChatApi, 'resolveMessageLink' | 'subscribeConversationDenials' | 'supports'>> {
	function sessionScope(generation: number) {
		return {
			generation,
			caches: new Map<string, CacheState>(),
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

	function cacheFor(orgId: string): CacheState {
		const { caches } = currentScope();
		let state = caches.get(orgId);
		if (!state) {
			state = {
				fence: new ConversationAccessFence(),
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
		const broadcastWithdrawal = (id: string) => {
			const listeners = conversationDenials.get(organizationId);
			for (const listener of [...(listeners ?? [])]) {
				ensureSession(generation);
				if (listeners?.has(listener)) listener(id);
			}
		};
		const denyMessageRead = (id: string) => {
			ensureSession(generation);
			forget(id);
			if (cache.fence.denyConversation(id).newlyConfirmed) broadcastWithdrawal(id);
		};
		const denyInventory = (known: readonly string[], notify: (id: string) => void) => {
			ensureSession(generation);
			const { withdrawn, newlyConfirmed } = cache.fence.denyInventory(known);
			const broadcastSet = new Set(newlyConfirmed);
			for (const id of withdrawn) {
				forget(id);
				if (broadcastSet.has(id)) broadcastWithdrawal(id);
				notify(id);
			}
		};
		return {
			cache,
			ensureActive,
			forget,
			broadcastWithdrawal,
			denyMessageRead,
			denyInventory
		};
	}

	function notifyLocal(orgId: string) {
		for (const listener of localListeners.get(orgId) ?? []) listener();
	}

	async function readConversationHistory(
		messagePath: string,
		convId: string,
		linkedThread: LinkedChatThread | undefined,
		signal: AbortSignal | undefined,
		ensureActive: () => void,
		ensureCurrent: () => void,
		denied: ReadonlySet<string>,
		onDenied: (id: string) => void,
		failed: Map<string, string>,
		onFailure: (err: unknown) => void,
		onLinkedThreadError: (err: ChatSnapshot['linkedThreadError']) => void
	) {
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
				onDenied(convId);
			}
		} catch (err) {
			ensureCurrent();
			onFailure(err);
			failed.set(convId, readError(err, 'Messages could not be loaded.'));
		}
		if (
			linkedThread?.conversationId === convId &&
			!denied.has(convId) &&
			(!items.some((message) => isLinkedRoot(message, linkedThread)) ||
				(linkedThread.messageId && !items.some((message) => isLinkedAnchor(message, linkedThread))))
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
					onDenied(convId);
				} else {
					ensureActive();
					historyAuthorized = true;
					const seen = new Set(items.map((message) => asRec(message)?.id));
					items = [...extra.filter((message) => !seen.has(asRec(message)?.id)), ...items];
				}
			} catch (err) {
				ensureCurrent();
				onLinkedThreadError({
					...linkedThread,
					message: readError(err, 'The linked thread could not be loaded.')
				});
			}
		}
		return { convId, items, historyAuthorized };
	}

	async function readSnapshot(
		organizationId: string,
		signal?: AbortSignal,
		linkedThread?: LinkedChatThread,
		onConversationDenied?: (id: string) => void,
		knownConversationIds?: readonly string[],
		supersededBy?: number
	): Promise<ChatSnapshot> {
		const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}/chat`;
		const { cache, ensureActive, forget, broadcastWithdrawal, denyMessageRead, denyInventory } =
			scopedRead(organizationId, signal);
		const ticket = cache.fence.beginRead(supersededBy);
		const denied = new Set<string>();
		const notifyDenial = (id: string) => {
			if (denied.has(id)) return;
			denied.add(id);
			if (!signal?.aborted) onConversationDenied?.(id);
		};
		let superseded = false;
		const ensureCurrent = () => {
			ensureActive();
			if (!cache.fence.isSuperseded(ticket)) return;
			if (!superseded) {
				superseded = true;
				for (const id of cache.fence.missingFromListing(knownConversationIds ?? [])) {
					notifyDenial(id);
				}
			}
			throw CONVERSATIONS_CHANGED;
		};
		// Channels are read after conversations so the conversations' feed positions cover them.
		const convRes = await safeRead(
			http,
			`${base}/conversations`,
			'Conversations could not be loaded.',
			signal,
			() => denyInventory(knownConversationIds ?? [], notifyDenial)
		);
		const chanRes = await safeRead(
			http,
			`${base}/channels`,
			'Channels could not be loaded.',
			signal
		).catch((err) => {
			if (signal?.aborted) throw err;
			return { channels: [] };
		});
		ensureCurrent();

		const positions = readFeedPositions(convRes);
		const listedIds = conversationListingIds(convRes);
		const { conversations, joinedIds, readAt, lastReadByConv, pinnedIds } = mergeConversations(
			convRes,
			chanRes
		);
		const candidateIds = new Set([
			...cache.fence.listedIds(),
			...(knownConversationIds ?? []),
			...listedIds
		]);
		const withdrawLocally = (id: string, clear = forget) => {
			if (denied.has(id)) return;
			listedIds.delete(id);
			delete readAt[id];
			clear(id);
			notifyDenial(id);
		};

		const observed = cache.fence.observeListing(ticket, [...listedIds], knownConversationIds ?? []);
		if (observed.superseded) ensureCurrent();
		for (const id of observed.fenced) withdrawLocally(id);
		const newlyConfirmedSet = new Set(observed.newlyConfirmed);
		for (const id of observed.omitted) {
			withdrawLocally(id, (omittedId) => {
				forget(omittedId);
				if (newlyConfirmedSet.has(omittedId)) broadcastWithdrawal(omittedId);
			});
		}

		const messagePath = `${base}/messages/list`;
		let linkedThreadError: ChatSnapshot['linkedThreadError'];
		const failed = new Map<string, string>();
		let failure: unknown;
		const reads = await Promise.allSettled(
			joinedIds
				.filter((id) => !denied.has(id))
				.map((convId) =>
					readConversationHistory(
						messagePath,
						convId,
						linkedThread,
						signal,
						ensureActive,
						ensureCurrent,
						denied,
						(id) => withdrawLocally(id, denyMessageRead),
						failed,
						(err) => {
							failure ??= err;
						},
						(err) => {
							linkedThreadError = err;
						}
					)
				)
		);
		ensureCurrent();
		for (const id of cache.fence.fencedForRead(ticket, candidateIds)) withdrawLocally(id);
		if (!linkedThread && failure) throw failure;
		const lists = reads.map((read) => {
			if (read.status === 'rejected') throw read.reason;
			return read.value;
		});

		const confirmedHistoryIds = lists
			.filter(({ convId, historyAuthorized }) => historyAuthorized && !denied.has(convId))
			.map(({ convId }) => convId);
		const reconciled = cache.fence.reconcileAuthorized(ticket, [...listedIds], confirmedHistoryIds);
		for (const id of reconciled.withdrawn) withdrawLocally(id);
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
			positions,
			...optField('directory', directory),
			...optField('linkedThreadError', linkedThreadError),
			...(failed.size ? { historyErrors: Object.fromEntries(failed) } : {})
		};
	}

	return Object.freeze({
		snapshot(
			organizationId: string,
			signal?: AbortSignal,
			linkedThread?: LinkedChatThread,
			onConversationDenied?: (id: string) => void,
			knownConversationIds?: readonly string[]
		): Promise<ChatSnapshot> {
			const notified = new Set<string>();
			const { generation } = currentScope();
			// Only a fresh read or an inventory denial advances the listing sequence, so each one
			// restarts every overlapping read at most once and restarts never cascade.
			const read = (supersededBy?: number): Promise<ChatSnapshot> =>
				readSnapshot(
					organizationId,
					signal,
					linkedThread,
					(id) => {
						if (notified.has(id)) return;
						notified.add(id);
						onConversationDenied?.(id);
					},
					knownConversationIds,
					supersededBy
				).catch((err: unknown) => {
					if (err !== CONVERSATIONS_CHANGED || signal?.aborted) throw err;
					ensureSession(generation);
					return read(cacheFor(organizationId).fence.currentListingSeq());
				});
			return read();
		},

		async resolveMessageLink(
			organizationId: string,
			messageId: string,
			signal: AbortSignal
		): Promise<LinkedChatThread | undefined> {
			const { ensureActive, denyMessageRead } = scopedRead(organizationId, signal);
			const link = await resolveChatMessageLink(
				{
					submit: (path, body, requestSignal, options) => {
						ensureActive();
						return http.submit(path, body, requestSignal, options);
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

		supports: (method: ChatCall['method']) => !!CALL_HANDLERS[method],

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

		subscribe(organizationId: string, positions: FeedPositions | undefined, listener: () => void) {
			let set = localListeners.get(organizationId);
			if (!set) {
				set = new Set();
				localListeners.set(organizationId, set);
			}
			set.add(listener);
			const stopStream = subscribe?.(organizationId, positions, listener) ?? (() => {});
			return () => {
				set?.delete(listener);
				stopStream();
			};
		}
	});
}
