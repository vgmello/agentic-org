import { ConversationAccessFence } from './conversation-access-fence';
import type {
	ChatAccepted,
	ChatMessage,
	ChatSnapshot,
	Conversation,
	Mute,
	Reaction
} from './types';
import { mapMessage, type DirectoryEntry } from './http-wire';

export interface CachedConversationHistory {
	messages: ChatMessage[];
	maxSeq: number;
	directory: DirectoryEntry[];
	readAt?: string;
}

export interface CacheState {
	fence: ConversationAccessFence;
	reactions: Map<string, { conversationId: string; values: Partial<Record<Reaction, string[]>> }>;
	lastMessageByConv: Map<string, string>;
	messagesByConv: Map<string, CachedConversationHistory>;
	lastSnapshot?: ChatSnapshot;
	lastActiveConversationId?: string;
	applied: Map<string, ChatAccepted>;
	mutes: Map<string, Mute>;
}

export function createCacheState(): CacheState {
	return {
		fence: new ConversationAccessFence(),
		reactions: new Map(),
		lastMessageByConv: new Map(),
		messagesByConv: new Map(),
		applied: new Map(),
		mutes: new Map()
	};
}

/** Picks `#general` if joined, otherwise the first joined member conversation (never a `!is_member` A2A DM). */
export function pickDefaultConversationId(
	conversations: readonly Conversation[],
	joinedIds?: readonly string[]
): string | undefined {
	if (!conversations.length) return undefined;
	const joined = joinedIds ? new Set(joinedIds) : undefined;
	const allowed = (c: Conversation) => (!joined || joined.has(c.id)) && c.is_member !== false;
	return (
		conversations.find((c) => c.auto?.type === 'general' && allowed(c))?.id ??
		conversations.find((c) => allowed(c))?.id
	);
}

/** Strips every trace of a denied/withdrawn conversation from a retained SWR snapshot. */
export function stripConversationFromSnapshot(
	snapshot: ChatSnapshot,
	conversationId: string
): ChatSnapshot {
	const state = snapshot.state;
	const readAt = { ...state.read_at };
	delete readAt[conversationId];
	const historyErrors = snapshot.historyErrors ? { ...snapshot.historyErrors } : undefined;
	if (historyErrors) delete historyErrors[conversationId];
	return {
		...snapshot,
		listedConversationIds: snapshot.listedConversationIds?.filter((id) => id !== conversationId),
		historyErrors: historyErrors && Object.keys(historyErrors).length ? historyErrors : undefined,
		linkedThreadError:
			snapshot.linkedThreadError?.conversationId === conversationId
				? undefined
				: snapshot.linkedThreadError,
		state: {
			...state,
			conversations: state.conversations.filter((c) => c.id !== conversationId),
			messages: state.messages.filter((m) => m.conversation_id !== conversationId),
			mutes: state.mutes.filter((m) => m.conversation_id !== conversationId),
			typing: state.typing.filter((t) => t.conversation_id !== conversationId),
			read_at: readAt,
			applied: Object.fromEntries(
				Object.entries(state.applied).filter(
					([, receipt]) => receipt.conversation_id !== conversationId
				)
			)
		}
	};
}

/** Clears retained SWR conversation and message caches for every org other than `activeOrgId`. */
export function clearOtherOrgCaches(caches: Map<string, CacheState>, activeOrgId: string): void {
	for (const [orgId, cache] of caches) {
		if (orgId === activeOrgId) continue;
		cache.messagesByConv.clear();
		cache.lastSnapshot = undefined;
		cache.lastActiveConversationId = undefined;
	}
}

/**
 * Decodes newly fetched conversation histories into `cache.messagesByConv` and assembles the
 * merged message list across all joined, non-denied conversations.
 */
export function mergeAndCollectMessages(
	fetchedLists: { convId: string; items: unknown[] }[],
	joinedIds: readonly string[],
	denied: ReadonlySet<string>,
	cache: CacheState,
	pinnedIds: ReadonlySet<string>,
	lastReadByConv: ReadonlyMap<string, string>,
	readAt: Record<string, string>,
	failed: ReadonlyMap<string, string>,
	fullScope: boolean,
	memberDirectoryByConv?: ReadonlyMap<string, DirectoryEntry[]>
) {
	const joinedSet = new Set(joinedIds);
	for (const cachedId of [...cache.messagesByConv.keys()]) {
		if (!joinedSet.has(cachedId) || denied.has(cachedId)) {
			cache.messagesByConv.delete(cachedId);
		}
	}

	const fetchedIds = new Set(fetchedLists.map(({ convId }) => convId));
	for (const [id, entry] of cache.reactions) {
		const touched = fullScope || fetchedIds.has(entry.conversationId);
		if (touched && !failed.has(entry.conversationId)) cache.reactions.delete(id);
	}
	for (const convId of [...cache.lastMessageByConv.keys()]) {
		const touched = fullScope || fetchedIds.has(convId);
		if ((touched && !failed.has(convId)) || !joinedSet.has(convId) || denied.has(convId)) {
			cache.lastMessageByConv.delete(convId);
		}
	}

	for (const { convId, items } of fetchedLists) {
		if (denied.has(convId) || failed.has(convId)) continue;
		const convMessages: ChatMessage[] = [];
		const convDir = new Map<string, DirectoryEntry>();
		let convMaxSeq = 0;
		const readMsgId = lastReadByConv.get(convId);
		for (const item of items) {
			const mapped = mapMessage(item, convId, pinnedIds);
			if (!mapped) continue;
			convMessages.push(mapped.message);
			convMaxSeq = Math.max(convMaxSeq, mapped.seq);
			if (mapped.message.reactions) {
				cache.reactions.set(mapped.message.id, {
					conversationId: convId,
					values: mapped.message.reactions
				});
			}
			cache.lastMessageByConv.set(convId, mapped.message.id);
			if (readMsgId && mapped.message.id === readMsgId && !readAt[convId]) {
				readAt[convId] = mapped.message.created_at;
			}
			if (mapped.sender) convDir.set(mapped.sender.id, mapped.sender);
		}
		cache.messagesByConv.set(convId, {
			messages: convMessages,
			maxSeq: convMaxSeq,
			directory: [...convDir.values()],
			readAt: readAt[convId]
		});
	}

	const messages: ChatMessage[] = [];
	const dirMap = new Map<string, DirectoryEntry>();
	if (memberDirectoryByConv) {
		for (const [convId, entries] of memberDirectoryByConv) {
			if (denied.has(convId)) continue;
			for (const member of entries) dirMap.set(member.id, member);
		}
	}
	let maxSeq = 0;
	for (const convId of joinedIds) {
		if (denied.has(convId) || failed.has(convId)) continue;
		const entry = cache.messagesByConv.get(convId);
		if (!entry) continue;
		for (const message of entry.messages) {
			const isPinned = pinnedIds.has(message.id);
			messages.push(
				Boolean(message.pinned) === isPinned ? message : { ...message, pinned: isPinned }
			);
		}
		maxSeq = Math.max(maxSeq, entry.maxSeq);
		if (!readAt[convId]) {
			const readMsgId = lastReadByConv.get(convId);
			const matched = readMsgId ? entry.messages.find((m) => m.id === readMsgId) : undefined;
			if (matched) readAt[convId] = matched.created_at;
			else if (entry.readAt) readAt[convId] = entry.readAt;
		}
		for (const sender of entry.directory) {
			const existing = dirMap.get(sender.id);
			dirMap.set(
				sender.id,
				existing && !existing.former ? { ...sender, former: undefined } : sender
			);
		}
	}

	return { messages, maxSeq, directory: dirMap.size ? [...dirMap.values()] : undefined };
}
