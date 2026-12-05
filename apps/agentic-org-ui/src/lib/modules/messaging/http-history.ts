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
import type { ChatRefusal, ChatSnapshot, Conversation } from './types';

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
	if (observed.stale || !cache.fence.isFresh(ticket.seq)) {
		throw {
			source: 'api',
			code: 'unavailable',
			message: 'Conversations could not be loaded.'
		} satisfies ChatRefusal;
	}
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
	for (const id of cache.fence.pendingWithdrawals(listedIds)) {
		denied.add(id);
		forget(id);
	}
	return conversations.filter(({ id }) => !denied.has(id));
}

/**
 * Picks speculative conversation IDs to launch in parallel with `/conversations` and `/channels` (1 RTT).
 * Skips any conversation already known from the retained snapshot to be unjoined so browsing
 * an open/invite channel never fires a speculative `POST /messages/list`.
 */
export function speculativeHistoryIds(
	fullScope: boolean,
	options: ChatSnapshotOptions | undefined,
	linkedThread: LinkedChatThread | undefined,
	cache: CacheState
): string[] {
	if (fullScope) return [];
	const skipSpeculative = (id: string, explicit: boolean) => {
		const snap = cache.lastSnapshot;
		if (!snap) return false;
		const conv = snap.state.conversations.find((c) => c.id === id);
		if (!explicit && conv?.is_member === false) return true;
		if (!snap.listedConversationIds) return false;
		return Boolean(conv) && !snap.listedConversationIds.includes(id);
	};
	const ids: string[] = [];
	const explicitPrimary = Boolean(options?.activeConversationId ?? linkedThread?.conversationId);
	const primary =
		options?.activeConversationId ??
		linkedThread?.conversationId ??
		cache.lastActiveConversationId ??
		(cache.lastSnapshot
			? pickDefaultConversationId(
					cache.lastSnapshot.state.conversations,
					cache.lastSnapshot.listedConversationIds
				)
			: undefined);
	if (primary && !skipSpeculative(primary, explicitPrimary)) ids.push(primary);
	if (
		linkedThread?.conversationId &&
		!ids.includes(linkedThread.conversationId) &&
		!skipSpeculative(linkedThread.conversationId, true)
	) {
		ids.push(linkedThread.conversationId);
	}
	return ids;
}

/**
 * Picks authoritative conversation IDs to include in this snapshot after `/conversations` settles.
 * Skips eager history prefetch for `!is_member` A2A conversations unless explicitly targeted via
 * `activeConversationId` or `linkedThread` (preserving direct `/chat?c=<id>` navigation).
 * Also includes any previously withdrawn conversation re-listed by the server so confirmed
 * history can restore access even in `historyScope: 'active'`.
 */
export function selectHistoryTargets(
	fullScope: boolean,
	options: ChatSnapshotOptions | undefined,
	linkedThread: LinkedChatThread | undefined,
	cache: CacheState,
	conversations: readonly Conversation[],
	allowedJoined: readonly string[]
): string[] {
	const allowedSet = new Set(allowedJoined);
	const nonMemberIds = new Set(conversations.filter((c) => c.is_member === false).map((c) => c.id));
	if (fullScope) {
		const targets = allowedJoined.filter((id) => !nonMemberIds.has(id));
		const explicitIds = [
			options?.activeConversationId,
			linkedThread?.conversationId,
			...cache.fence.pendingWithdrawals(allowedJoined)
		];
		for (const id of explicitIds) {
			if (id && allowedSet.has(id) && !targets.includes(id)) targets.push(id);
		}
		return targets;
	}
	const preferred =
		(options?.activeConversationId && allowedSet.has(options.activeConversationId)
			? options.activeConversationId
			: undefined) ??
		(linkedThread?.conversationId && allowedSet.has(linkedThread.conversationId)
			? linkedThread.conversationId
			: undefined) ??
		(cache.lastActiveConversationId &&
		allowedSet.has(cache.lastActiveConversationId) &&
		!nonMemberIds.has(cache.lastActiveConversationId)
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
	for (const id of cache.fence.pendingWithdrawals(allowedJoined)) {
		if (!targets.includes(id)) targets.push(id);
	}
	return targets;
}

/** Reads one conversation's recent history (plus linked thread pages when non-speculative) without rejecting. */
export async function readConversationHistory(
	http: GatewayHttpTransport,
	messagePath: string,
	convId: string,
	linkedThread: LinkedChatThread | undefined,
	signal: AbortSignal | undefined,
	ensureActive: () => void,
	onDenied?: (id: string) => void,
	speculative = false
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
			if (!speculative) onDenied?.(convId);
		}
	} catch (err) {
		error = err;
		errorMessage = readError(err, 'Messages could not be loaded.');
	}
	if (
		!speculative &&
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
				onDenied?.(convId);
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

/** Supplements a confirmed speculative outcome with missing linked-thread pages when needed. */
export async function completeLinkedThreadHistory(
	http: GatewayHttpTransport,
	messagePath: string,
	outcome: HistoryReadOutcome,
	linkedThread: LinkedChatThread | undefined,
	signal: AbortSignal | undefined,
	ensureActive: () => void,
	onDenied: (id: string) => void
): Promise<HistoryReadOutcome> {
	if (
		outcome.denied ||
		linkedThread?.conversationId !== outcome.convId ||
		(outcome.items.some((message) => isLinkedRoot(message, linkedThread)) &&
			(!linkedThread.messageId ||
				outcome.items.some((message) => isLinkedAnchor(message, linkedThread))))
	) {
		return outcome;
	}
	try {
		const extra = await linkedThreadMessages(http, messagePath, linkedThread, ensureActive, signal);
		if (extra === undefined) {
			onDenied(outcome.convId);
			return { ...outcome, denied: true };
		}
		ensureActive();
		const seen = new Set(outcome.items.map((message) => asRec(message)?.id));
		return {
			...outcome,
			historyAuthorized: true,
			items: [...extra.filter((message) => !seen.has(asRec(message)?.id)), ...outcome.items]
		};
	} catch (err) {
		return {
			...outcome,
			linkedThreadError: {
				...linkedThread,
				message: readError(err, 'The linked thread could not be loaded.')
			}
		};
	}
}

/** Resolves history for one confirmed-joined `convId`, reusing any speculative in-flight read safely. */
export async function resolveTargetHistory(params: {
	http: GatewayHttpTransport;
	messagePath: string;
	convId: string;
	speculative: Promise<HistoryReadOutcome> | undefined;
	linkedThread: LinkedChatThread | undefined;
	signal: AbortSignal | undefined;
	ensureActive: () => void;
	onDenied: (id: string) => void;
}): Promise<HistoryReadOutcome> {
	const { http, messagePath, convId, speculative, linkedThread, signal, ensureActive, onDenied } =
		params;
	if (speculative) {
		const raw = await speculative;
		if (raw.denied) {
			onDenied(convId);
			return raw;
		}
		return completeLinkedThreadHistory(
			http,
			messagePath,
			raw,
			linkedThread,
			signal,
			ensureActive,
			onDenied
		);
	}
	return readConversationHistory(
		http,
		messagePath,
		convId,
		linkedThread,
		signal,
		ensureActive,
		onDenied
	);
}
