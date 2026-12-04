import { appSession } from '$lib/platform/auth/app-session.svelte';
import { unavailableCall } from '$lib/platform/unavailable-api';
import { newId } from '$lib/modules/organization/commands';
import { resumeFeeds, type FeedPositions } from '$lib/platform/http/event-cursor';
import { createHttpChatApi } from './http-api';
import type {
	ChatAccepted,
	ChatCall,
	ChatCallStatus,
	ChatSnapshot,
	Conversation,
	LinkedChatThread
} from './types';

export type { LinkedChatThread };

export interface ChatSnapshotOptions {
	/** Active conversation ID to fetch in parallel with `/conversations` and `/channels` (1 RTT). */
	activeConversationId?: string;
	/**
	 * `'active'` fetches `POST /chat/messages/list` only for the active/default conversation
	 * (plus any `linkedThread`) while reusing session-cached histories for other listed conversations.
	 * `'all'` fetches every joined conversation (used for global Mentions/Threads/Search views).
	 */
	historyScope?: 'active' | 'all';
}

/**
 * What the Chat screen needs from an office: a snapshot, the chat calls, delivery reconciliation,
 * and a signal when something changed. Production routes through the signed-in browser gateway and
 * fails closed when signed out; under `bun run dev:mock`, `e2e/fakes/modules/messaging.ts`
 * (re-exporting `e2e/fakes/modules/chat.ts`) stands in for this file.
 */
export interface ChatApi {
	snapshot(
		organizationId: string,
		signal?: AbortSignal,
		linkedThread?: LinkedChatThread,
		onConversationDenied?: (id: string) => void,
		knownConversationIds?: readonly string[],
		options?: ChatSnapshotOptions
	): Promise<ChatSnapshot>;
	/** Lightweight conversation/channel metadata without fetching message histories. */
	listConversations?(organizationId: string, signal?: AbortSignal): Promise<Conversation[]>;
	/** Session-scoped retained snapshot for 0ms stale-while-revalidate paints across route navigations. */
	cachedSnapshot?(organizationId: string): ChatSnapshot | undefined;
	/** Resolve a message-only permalink through authorized conversation history. */
	resolveMessageLink?(
		organizationId: string,
		messageId: string,
		signal: AbortSignal
	): Promise<LinkedChatThread | undefined>;
	/** Rejects with the error the office gave (a `ChatRefusal`, which `toAppError` passes through). */
	command(organizationId: string, call: ChatCall): Promise<ChatAccepted>;
	/** Calls `listener` whenever the conversations change after `positions` (a snapshot's). Returns the way to stop. */
	subscribe(
		organizationId: string,
		positions: FeedPositions | undefined,
		listener: () => void
	): () => void;
	/** What became of a call whose answer was lost, by its change id (`msg.status`, CHAT-40). */
	status(organizationId: string, changeId: string): Promise<ChatCallStatus>;
	/** Whether the office can perform this call; absent means every call (the mock engine). */
	supports?(method: ChatCall['method']): boolean;
	/** Reports confirmed conversation withdrawals from shared Chat snapshots in this organization. */
	subscribeConversationDenials?(organizationId: string, listener: (id: string) => void): () => void;
}

/** A call without its change id, which `chatSender` adds (one fresh UUIDv7 per call). */
export type ChatDraft = ChatCall extends infer C
	? C extends unknown
		? Omit<C, 'change_id'>
		: never
	: never;

/** Bind one explicit API; test composition uses the same sender without a production fallback. */
export const chatSender =
	(api: ChatApi) =>
	(organizationId: string) =>
	(draft: ChatDraft): Promise<ChatAccepted> =>
		api.command(organizationId, { ...draft, change_id: newId() } as ChatCall);

function signedInSession() {
	return appSession.state.kind === 'signed-in' ? appSession.state.session : undefined;
}

function subscribeMessagingFeeds(
	organizationId: string,
	positions: FeedPositions | undefined,
	listener: () => void
): () => void {
	const session = signedInSession();
	if (!session) return () => {};
	const scope = {
		kind: 'organization' as const,
		instance_id: session.instance_id,
		org_id: organizationId
	};
	return appSession
		.controller()
		.subscribeEvents([...resumeFeeds(scope, positions), { scope, feed: 'presence' }], {
			onChange: () => listener(),
			onResync: () => listener()
		});
}

const gatewayChatApi = createHttpChatApi({
	http: {
		read: (path, signal, options) => appSession.controller().read(path, signal, options),
		submit: (path, body, signal, options) =>
			appSession.controller().submit(path, body, signal, options)
	},
	subscribe: subscribeMessagingFeeds,
	sessionGeneration: () => appSession.sessionGeneration,
	viewerId: (organizationId) =>
		signedInSession()?.organizations.find((o) => o.org_id === organizationId)?.employee_id
});

appSession.onStateChanged?.((state) => {
	if (state.kind === 'signed-out') gatewayChatApi.clearCache();
});
appSession.onSessionEnded?.(() => {
	gatewayChatApi.clearCache();
});

export const chatApi: ChatApi = Object.freeze<ChatApi>({
	snapshot: (
		organizationId,
		signal,
		linkedThread,
		onConversationDenied,
		knownConversationIds,
		options
	) =>
		signedInSession()
			? gatewayChatApi.snapshot(
					organizationId,
					signal,
					linkedThread,
					onConversationDenied,
					knownConversationIds,
					options
				)
			: unavailableCall(),
	listConversations: (organizationId, signal) =>
		signedInSession()
			? gatewayChatApi.listConversations(organizationId, signal)
			: unavailableCall(),
	cachedSnapshot: (organizationId) =>
		signedInSession() ? gatewayChatApi.cachedSnapshot(organizationId) : undefined,
	resolveMessageLink: (organizationId, messageId, signal) =>
		signedInSession()
			? gatewayChatApi.resolveMessageLink(organizationId, messageId, signal)
			: unavailableCall(),
	command: (organizationId, call) =>
		signedInSession() ? gatewayChatApi.command(organizationId, call) : unavailableCall(),
	status: (organizationId, changeId) =>
		signedInSession() ? gatewayChatApi.status(organizationId, changeId) : unavailableCall(),
	supports: (method) => gatewayChatApi.supports(method),
	subscribeConversationDenials: (organizationId, listener) =>
		signedInSession()
			? gatewayChatApi.subscribeConversationDenials(organizationId, listener)
			: () => {},
	subscribe: (organizationId, positions, listener) =>
		signedInSession() ? gatewayChatApi.subscribe(organizationId, positions, listener) : () => {}
});

export const sender = chatSender(chatApi);
