import { readFeedPositions, type FeedPositions } from '$lib/platform/http/event-cursor';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import type { ChatApi, ChatSnapshotOptions, LinkedChatThread } from './api';
import {
	clearOtherOrgCaches,
	createCacheState,
	mergeAndCollectMessages,
	type CacheState
} from './http-cache';
import {
	CALL_HANDLERS,
	conversationListingIds,
	forgetConversation,
	mergeConversations,
	type DispatchContext
} from './http-dispatch';
import {
	readChatListings,
	readConversationHistory,
	readConversationInventory,
	selectHistoryTargets,
	speculativeHistoryIds,
	type HistoryReadOutcome
} from './http-history';
import { resolveChatMessageLink } from './http-message-link';
import { optField } from './http-wire';
import type {
	ChatAccepted,
	ChatCall,
	ChatCallStatus,
	ChatRefusal,
	ChatSnapshot,
	Conversation
} from './types';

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
	Required<
		Pick<
			ChatApi,
			| 'listConversations'
			| 'cachedSnapshot'
			| 'resolveMessageLink'
			| 'subscribeConversationDenials'
			| 'supports'
		>
	> & { clearCache: () => void } {
	function sessionScope(generation: number) {
		return {
			generation,
			activeOrgId: undefined as string | undefined,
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
		const current = currentScope();
		if (current.activeOrgId && current.activeOrgId !== orgId) {
			clearOtherOrgCaches(current.caches, orgId);
		}
		current.activeOrgId = orgId;
		let state = current.caches.get(orgId);
		if (!state) {
			state = createCacheState();
			current.caches.set(orgId, state);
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

	async function readSnapshot(
		organizationId: string,
		signal?: AbortSignal,
		linkedThread?: LinkedChatThread,
		onConversationDenied?: (id: string) => void,
		knownConversationIds?: readonly string[],
		options?: ChatSnapshotOptions,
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

		const fullScope =
			(options?.historyScope ?? (options?.activeConversationId ? 'active' : 'all')) === 'all';
		const messagePath = `${base}/messages/list`;
		const speculativeIds = speculativeHistoryIds(fullScope, options, linkedThread, cache);

		// Launch /conversations, /channels, and any known active conversation's messages/list in parallel (1 RTT).
		const listingsPromise = readChatListings(http, base, signal, () =>
			denyInventory(knownConversationIds ?? [], notifyDenial)
		);
		const speculativeMap = new Map<string, Promise<HistoryReadOutcome>>();
		for (const convId of speculativeIds) {
			speculativeMap.set(
				convId,
				readConversationHistory(
					http,
					messagePath,
					convId,
					linkedThread,
					signal,
					ensureActive,
					denyMessageRead
				)
			);
		}
		const [convRes, chanRes] = await listingsPromise;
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

		const targetIds = selectHistoryTargets(
			fullScope,
			options,
			linkedThread,
			cache,
			conversations,
			joinedIds.filter((id) => !denied.has(id))
		);

		let linkedThreadError: ChatSnapshot['linkedThreadError'];
		const failed = new Map<string, string>();
		let failure: unknown;
		const outcomes = await Promise.all(
			targetIds.map(
				(convId) =>
					speculativeMap.get(convId) ??
					readConversationHistory(
						http,
						messagePath,
						convId,
						linkedThread,
						signal,
						ensureActive,
						denyMessageRead
					)
			)
		);
		ensureCurrent();

		const lists: { convId: string; items: unknown[]; historyAuthorized: boolean }[] = [];
		for (const outcome of outcomes) {
			if (outcome.denied) {
				withdrawLocally(outcome.convId);
				continue;
			}
			if (outcome.error !== undefined) {
				failure ??= outcome.error;
				failed.set(outcome.convId, outcome.errorMessage ?? 'Messages could not be loaded.');
			}
			if (outcome.linkedThreadError) linkedThreadError = outcome.linkedThreadError;
			lists.push({
				convId: outcome.convId,
				items: outcome.items,
				historyAuthorized: outcome.historyAuthorized
			});
		}

		for (const id of cache.fence.fencedForRead(ticket, candidateIds)) withdrawLocally(id);
		if (!linkedThread && failure) throw failure;

		const confirmedHistoryIds = lists
			.filter(({ convId, historyAuthorized }) => historyAuthorized && !denied.has(convId))
			.map(({ convId }) => convId);
		const reconciled = cache.fence.reconcileAuthorized(ticket, [...listedIds], confirmedHistoryIds);
		for (const id of reconciled.withdrawn) withdrawLocally(id);
		for (const id of denied) failed.delete(id);
		if (linkedThread && denied.has(linkedThread.conversationId)) linkedThreadError = undefined;

		const { messages, maxSeq, directory } = mergeAndCollectMessages(
			lists.filter(({ convId }) => !denied.has(convId)),
			joinedIds,
			denied,
			cache,
			pinnedIds,
			lastReadByConv,
			readAt,
			failed,
			fullScope
		);
		if (!fullScope && targetIds[0] && !denied.has(targetIds[0])) {
			cache.lastActiveConversationId = targetIds[0];
		}
		const snapshot: ChatSnapshot = {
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
		if (!failed.size && !linkedThreadError) cache.lastSnapshot = snapshot;
		return snapshot;
	}

	function listConversations(
		organizationId: string,
		signal?: AbortSignal
	): Promise<Conversation[]> {
		const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}/chat`;
		const scoped = scopedRead(organizationId, signal);
		return readConversationInventory({ http, base, signal, ...scoped });
	}

	return Object.freeze({
		snapshot(
			organizationId: string,
			signal?: AbortSignal,
			linkedThread?: LinkedChatThread,
			onConversationDenied?: (id: string) => void,
			knownConversationIds?: readonly string[],
			options?: ChatSnapshotOptions
		): Promise<ChatSnapshot> {
			const notified = new Set<string>();
			const { generation } = currentScope();
			const reportDenial = (id: string) => {
				if (notified.has(id)) return;
				notified.add(id);
				onConversationDenied?.(id);
			};
			// Only a fresh read or an inventory denial advances the listing sequence, so each one
			// restarts every overlapping read at most once and restarts never cascade.
			const read = (supersededBy?: number): Promise<ChatSnapshot> =>
				readSnapshot(
					organizationId,
					signal,
					linkedThread,
					reportDenial,
					knownConversationIds,
					options,
					supersededBy
				).catch((err: unknown) => {
					if (err !== CONVERSATIONS_CHANGED || signal?.aborted) throw err;
					ensureSession(generation);
					return read(cacheFor(organizationId).fence.currentListingSeq());
				});
			return read();
		},

		listConversations,

		cachedSnapshot(organizationId: string): ChatSnapshot | undefined {
			const current = currentScope();
			return current.activeOrgId === organizationId
				? current.caches.get(organizationId)?.lastSnapshot
				: undefined;
		},

		clearCache() {
			for (const cache of scope.caches.values()) {
				cache.messagesByConv.clear();
				cache.lastSnapshot = undefined;
				cache.lastActiveConversationId = undefined;
			}
			scope.activeOrgId = undefined;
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
