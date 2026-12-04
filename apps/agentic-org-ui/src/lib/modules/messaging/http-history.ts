import { asRec, asStr, type Rec } from '$lib/platform/http/decode';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import type { ChatSnapshotOptions, LinkedChatThread } from './api';
import { pickDefaultConversationId, type CacheState } from './http-cache';
import {
	conversationListingIds,
	mergeConversations,
	readChatMessagesPage,
	safeRead
} from './http-dispatch';
import { isLinkedAnchor, isLinkedRoot, linkedThreadMessages } from './http-linked-thread';
import type { ChatSnapshot, Conversation } from './types';

export function readChatListings(
	http: GatewayHttpTransport,
	base: string,
	signal: AbortSignal | undefined,
	onInventoryDenied: () => void
): Promise<[Rec, Rec]> {
	return Promise.all([
		safeRead(
			http,
			`${base}/conversations`,
			'Conversations could not be loaded.',
			signal,
			onInventoryDenied
		),
		safeRead(http, `${base}/channels`, 'Channels could not be loaded.', signal).catch((err) => {
			if (signal?.aborted) throw err;
			return { channels: [] };
		})
	]);
}

export async function readConversationInventory(params: {
	http: GatewayHttpTransport;
	base: string;
	signal?: AbortSignal;
	cache: CacheState;
	ensureActive: () => void;
	forget: (id: string) => void;
	broadcastWithdrawal: (id: string) => void;
	denyInventory: (known: readonly string[], notify: (id: string) => void) => void;
}): Promise<Conversation[]> {
	const { http, base, signal, cache, ensureActive, forget, broadcastWithdrawal, denyInventory } =
		params;
	const ticket = cache.fence.beginRead();
	const denied = new Set<string>();
	const [convRes, chanRes] = await readChatListings(http, base, signal, () =>
		denyInventory([], (id) => denied.add(id))
	);
	ensureActive();
	const listedIds = conversationListingIds(convRes);
	const { conversations } = mergeConversations(convRes, chanRes);
	const observed = cache.fence.observeListing(ticket, [...listedIds], []);
	for (const id of observed.fenced) {
		denied.add(id);
		forget(id);
	}
	const newlyConfirmedSet = new Set(observed.newlyConfirmed);
	for (const id of observed.omitted) {
		denied.add(id);
		forget(id);
		if (newlyConfirmedSet.has(id)) broadcastWithdrawal(id);
	}
	for (const id of cache.fence.fencedForRead(ticket, listedIds)) {
		denied.add(id);
		forget(id);
	}
	return conversations.filter(({ id }) => !denied.has(id));
}

export interface HistoryReadOutcome {
	convId: string;
	items: unknown[];
	historyAuthorized: boolean;
	denied: boolean;
	error?: unknown;
	errorMessage?: string;
	linkedThreadError?: ChatSnapshot['linkedThreadError'];
}

function readError(err: unknown, fallback: string): string {
	return asStr(asRec(err)?.message) || fallback;
}

/** Picks speculative conversation IDs to launch in parallel with `/conversations` and `/channels` (1 RTT). */
export function speculativeHistoryIds(
	fullScope: boolean,
	options: ChatSnapshotOptions | undefined,
	linkedThread: LinkedChatThread | undefined,
	cache: CacheState
): string[] {
	if (fullScope) return [];
	const ids: string[] = [];
	const primary =
		options?.activeConversationId ??
		linkedThread?.conversationId ??
		cache.lastActiveConversationId ??
		(cache.lastSnapshot
			? pickDefaultConversationId(cache.lastSnapshot.state.conversations)
			: undefined);
	if (primary) ids.push(primary);
	if (linkedThread?.conversationId && !ids.includes(linkedThread.conversationId)) {
		ids.push(linkedThread.conversationId);
	}
	return ids;
}

/** Picks authoritative conversation IDs to include in this snapshot after `/conversations` settles. */
export function selectHistoryTargets(
	fullScope: boolean,
	options: ChatSnapshotOptions | undefined,
	linkedThread: LinkedChatThread | undefined,
	cache: CacheState,
	conversations: readonly Conversation[],
	allowedJoined: readonly string[]
): string[] {
	if (fullScope) return [...allowedJoined];
	const allowedSet = new Set(allowedJoined);
	const preferred =
		(options?.activeConversationId && allowedSet.has(options.activeConversationId)
			? options.activeConversationId
			: undefined) ??
		(linkedThread?.conversationId && allowedSet.has(linkedThread.conversationId)
			? linkedThread.conversationId
			: undefined) ??
		(cache.lastActiveConversationId && allowedSet.has(cache.lastActiveConversationId)
			? cache.lastActiveConversationId
			: undefined) ??
		pickDefaultConversationId(conversations, allowedJoined);
	const targets = preferred ? [preferred] : [];
	if (
		linkedThread?.conversationId &&
		allowedSet.has(linkedThread.conversationId) &&
		!targets.includes(linkedThread.conversationId)
	) {
		targets.push(linkedThread.conversationId);
	}
	return targets;
}

/** Reads one conversation's recent history (plus linked thread pages when needed) without rejecting. */
export async function readConversationHistory(
	http: GatewayHttpTransport,
	messagePath: string,
	convId: string,
	linkedThread: LinkedChatThread | undefined,
	signal: AbortSignal | undefined,
	ensureActive: () => void,
	onDenied: (id: string) => void
): Promise<HistoryReadOutcome> {
	let items: unknown[] = [];
	let historyAuthorized = false;
	let denied = false;
	let error: unknown;
	let errorMessage: string | undefined;
	let linkedThreadError: ChatSnapshot['linkedThreadError'];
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
			denied = true;
			onDenied(convId);
		}
	} catch (err) {
		error = err;
		errorMessage = readError(err, 'Messages could not be loaded.');
	}
	if (
		linkedThread?.conversationId === convId &&
		!denied &&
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
				denied = true;
				onDenied(convId);
			} else {
				ensureActive();
				historyAuthorized = true;
				const seen = new Set(items.map((message) => asRec(message)?.id));
				items = [...extra.filter((message) => !seen.has(asRec(message)?.id)), ...items];
			}
		} catch (err) {
			linkedThreadError = {
				...linkedThread,
				message: readError(err, 'The linked thread could not be loaded.')
			};
		}
	}
	return { convId, items, historyAuthorized, denied, error, errorMessage, linkedThreadError };
}
