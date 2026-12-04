import { tick } from 'svelte';
import { toAppError } from '$lib/proto';
import {
	locate,
	repliesTo,
	titleOf,
	type ChatCall,
	type ChatContext,
	type ChatMessage,
	type ChatSnapshot,
	type ChatSnapshotOptions,
	type ChatState,
	type ChatView,
	type CommandEnv,
	type Conversation
} from '$lib/modules/messaging';
import type { OrgSnapshot } from '$lib/proto';
import type { ChatApi } from '../../api';
import { linkedThreadIn, urlLocation } from '../../helpers';
import type { ChatLoadResult } from './chat-loader';
import type { ChatLocation, ChatPanelKind, PendingMessage } from '../../types';
import { scrollMessageBelowStickyHeader } from './chat-scroll';

/** Resolves whether Chat should fetch only the active conversation (1 RTT) or full history (Search/Mentions/Threads). */
export function resolveChatHistoryTarget(
	search: string,
	view: ChatView,
	searching: boolean,
	started: boolean
): ChatSnapshotOptions {
	const loc = urlLocation(search);
	if (searching || loc.query) return { historyScope: 'all' };
	if (started ? view.type !== 'conversation' : loc.view === 'mentions' || loc.view === 'threads') {
		return { historyScope: 'all' };
	}
	const activeConversationId =
		view.type === 'conversation'
			? view.id
			: (loc.conversation ?? linkedThreadIn(search)?.conversationId);
	return { activeConversationId, historyScope: 'active' };
}

export function chatViewChanged(current: ChatView, next: ChatView): boolean {
	return (
		next.type !== current.type ||
		(next.type === 'conversation' && current.type === 'conversation' && next.id !== current.id)
	);
}

export function chatViewTitle(
	searching: boolean,
	view: ChatView,
	conversation: Conversation | undefined,
	ctx: ChatContext
): string {
	if (searching) return 'Search';
	if (view.type === 'mentions') return 'Mentions';
	if (view.type === 'threads') return 'Threads';
	return conversation ? titleOf(conversation, ctx, ctx.actor) : 'Chat';
}

export function chatCommandEnv(
	snapshot: OrgSnapshot,
	ctx: ChatContext,
	conversation: Conversation | undefined,
	chatState: ChatState | undefined
): CommandEnv {
	return {
		projects: (snapshot.projects ?? []).map((p) => ({ id: p.id, name: p.name })),
		members: ctx.members,
		conversationTitle:
			conversation && chatState ? titleOf(conversation, ctx, ctx.actor) : 'this conversation'
	};
}

export function findThreadAnchorHighlight(
	search: string,
	currentHighlight: string | undefined,
	snap: ChatSnapshot,
	viewId: string | undefined
): string | undefined {
	const anchor = urlLocation(search).message;
	if (!anchor || currentHighlight === anchor) return undefined;
	return snap.state.messages.some((m) => m.id === anchor && m.conversation_id === viewId)
		? anchor
		: undefined;
}

export function resolveChatPanelKind(
	conversation: Conversation | undefined,
	shownRoot: ChatMessage | undefined,
	showMembers: boolean,
	showPins: boolean
): ChatPanelKind | undefined {
	if (!conversation) return undefined;
	if (shownRoot) return 'thread';
	if (showMembers) return 'members';
	return showPins ? 'pins' : undefined;
}

export function buildChatPlaceUrl(
	baseUrl: URL,
	view: ChatView,
	threadRoot: string | undefined,
	query: string,
	messageId?: string,
	requireMessage = false
): URL {
	const next = new URL(baseUrl);
	for (const key of ['c', 'm', 'thread', 'focus', 'v', 'q']) next.searchParams.delete(key);
	if (view.type === 'conversation') next.searchParams.set('c', view.id);
	else next.searchParams.set('v', view.type);
	if (threadRoot) next.searchParams.set('thread', threadRoot);
	if (messageId) {
		next.searchParams.set('m', messageId);
		if (threadRoot && requireMessage) next.searchParams.set('focus', 'message');
	}
	if (query.trim()) next.searchParams.set('q', query);
	return next;
}

export interface ResolvedLocationTarget {
	redirectInbox?: true;
	view: ChatView;
	query: string;
	threadRoot?: string;
	highlight?: string;
	unresolvedMessage?: string;
}

export function resolveChatLocation(
	chatState: ChatState,
	loc: ChatLocation
): ResolvedLocationTarget {
	let found = locate(chatState, loc);
	// An explicit thread belongs to its requested conversation, even with a conflicting anchor.
	if (loc.thread && loc.conversation && found.conversation?.id !== loc.conversation)
		found = locate(chatState, { conversation: loc.conversation });
	if (loc.message && !loc.thread && !found.message) {
		return { view: { type: 'mentions' }, query: loc.query ?? '', unresolvedMessage: loc.message };
	}
	if (!found.conversation) {
		if (loc.thread && loc.conversation) {
			return {
				view: { type: 'conversation', id: loc.conversation },
				query: loc.query ?? '',
				threadRoot: loc.thread
			};
		}
		if (loc.view === 'needs') return { redirectInbox: true, view: { type: 'mentions' }, query: '' };
		const general = chatState.conversations.find((c) => c.auto?.type === 'general');
		const view: ChatView =
			loc.view === 'mentions' || loc.view === 'threads' || !general
				? { type: loc.view === 'threads' ? 'threads' : 'mentions' }
				: { type: 'conversation', id: general.id };
		return { view, query: loc.query ?? '', threadRoot: loc.thread };
	}
	const threadRoot =
		loc.thread ??
		found.message?.thread_root_id ??
		(found.message && repliesTo(chatState, found.message.id).length ? found.message.id : undefined);
	return {
		view: { type: 'conversation', id: found.conversation.id },
		query: loc.query ?? '',
		threadRoot,
		highlight: found.message?.id
	};
}

export function scrollMessageIntoView(
	messageId: string | undefined,
	listEl?: HTMLElement | (() => HTMLElement | undefined)
): void {
	scrollMessageBelowStickyHeader(listEl, messageId);
}

export function computeQueryNavigation(
	value: string,
	currentUrl: URL,
	pendingPlace: URL | undefined,
	state: Record<string, unknown> & { chatSearchEntry?: true }
):
	| { kind: 'back' }
	| { kind: 'navigate'; next: URL; replaceState: boolean; state?: Record<string, unknown> } {
	const next = new URL(pendingPlace ?? currentUrl);
	const existingSearch = currentUrl.searchParams.has('q');
	if (value.trim()) {
		next.searchParams.set('q', value);
		return {
			kind: 'navigate',
			next,
			replaceState: existingSearch,
			state: existingSearch ? state : { ...state, chatSearchEntry: true }
		};
	}
	if (existingSearch && state.chatSearchEntry) return { kind: 'back' };
	next.searchParams.delete('q');
	return { kind: 'navigate', next, replaceState: existingSearch };
}

export function findNewMarkerMessageId(
	readMarker: string | undefined,
	shown: readonly ChatMessage[] | undefined,
	viewerId: string
): string | undefined {
	if (!readMarker || !shown) return undefined;
	return shown.find((m) => m.from !== viewerId && m.created_at > readMarker)?.id;
}

export async function restoreTemporaryFocus(
	origin: Element | null,
	place: string,
	currentPlace: () => string,
	target: () => HTMLElement | null,
	fallback: () => HTMLElement | undefined
): Promise<void> {
	await tick();
	if (
		!origin ||
		place !== currentPlace() ||
		(document.activeElement !== document.body && document.activeElement !== origin)
	) {
		return;
	}
	const next = target() ?? fallback();
	if (!next) return;
	const temporary = next.tabIndex < 0 && !next.hasAttribute('tabindex');
	if (temporary) next.tabIndex = -1;
	next.focus({ preventScroll: true });
	if (temporary) {
		const clear = () => {
			if (next.getAttribute('tabindex') === '-1') next.removeAttribute('tabindex');
		};
		if (document.activeElement === next) next.addEventListener('blur', clear, { once: true });
		else clear();
	}
}

export async function deliverPendingMessage(input: {
	chatApi: ChatApi;
	organizationId: string;
	p: PendingMessage;
	retry: boolean;
	retryButton?: HTMLElement;
	focusPlace: () => string;
	/** How the read ended: ok (its snapshot is on screen), superseded by a newer read, or failed. */
	reload: () => Promise<ChatLoadResult>;
	listEl: () => HTMLElement | undefined;
}): Promise<void> {
	const { p } = input;
	const origin = input.retry ? document.activeElement : null;
	const area = (input.retryButton ?? origin)?.closest('[data-focus-scope]');
	const place = input.focusPlace();
	let deliveredId: string | undefined;
	const background: { refresh?: Promise<ChatLoadResult> } = {};
	const reload = () => (background.refresh = Promise.resolve().then(input.reload));
	const restore = origin
		? () =>
				restoreTemporaryFocus(
					origin,
					place,
					input.focusPlace,
					() =>
						area?.querySelector<HTMLElement>(
							`[data-id="${CSS.escape(deliveredId ?? p.change_id)}"]`
						) ?? null,
					input.listEl
				)
		: undefined;
	p.status = 'sending';
	p.error = undefined;
	// Retry hides its button. Focus the still-visible optimistic row while the request runs.
	if (restore) void restore();
	try {
		const accepted = await input.chatApi.command(input.organizationId, {
			method: 'msg.send',
			change_id: p.change_id,
			conversation_id: p.conversation_id,
			thread_root_id: p.thread_root_id,
			also_in_channel: p.also_in_channel,
			kind: 'msg',
			body: p.body,
			attachments: p.attachments.length ? p.attachments : undefined,
			attachment_ids: p.attachment_ids?.length ? p.attachment_ids : undefined
		} satisfies ChatCall);
		deliveredId = accepted.id ?? p.change_id;
		p.delivered_id = deliveredId;
		p.status = 'delivered';
		// Display the ACK immediately; refresh is background reconciliation, not part of delivery.
		void reload().catch(() => {});
	} catch (e) {
		const error = toAppError(e);
		if (error.code === 'unavailable') {
			await checkPendingMessageStatus({ ...input, reload });
			deliveredId = p.delivered_id;
		} else {
			p.status = 'failed';
			p.error = error.message;
		}
	}
	if (restore) {
		await restore();
		// A background snapshot may replace the optimistic row. Restore again only if
		// focus was lost, never if the user moved elsewhere while waiting.
		void background.refresh?.then(restore, restore);
	}
}

async function checkPendingMessageStatus(input: {
	chatApi: ChatApi;
	organizationId: string;
	p: PendingMessage;
	/** How the read ended: ok (its snapshot is on screen), superseded by a newer read, or failed. */
	reload: () => Promise<ChatLoadResult>;
}): Promise<void> {
	const { p } = input;
	p.status = 'checking';
	try {
		const known = await input.chatApi.status(input.organizationId, p.change_id);
		if (known.state === 'applied') {
			p.delivered_id = known.accepted.id ?? p.change_id;
			p.status = 'delivered';
			void input.reload().catch(() => {});
		} else {
			p.status = 'failed';
			p.error = 'the office has no record of it. Retry sends it once.';
		}
	} catch {
		p.status = 'failed';
		p.error = 'Delivery could not be confirmed. Retry uses the same message ID.';
	}
}
