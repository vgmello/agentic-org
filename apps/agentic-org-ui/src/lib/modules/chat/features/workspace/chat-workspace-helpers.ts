import { tick } from 'svelte';
import { toast } from 'svelte-sonner';
import { toAppError } from '$lib/proto';
import {
	conversationWatermark,
	locate,
	repliesTo,
	shouldAutoReopenClosedDm,
	titleOf,
	type ChatCall,
	type ChatContext,
	type ChatMessage,
	type ChatSnapshot,
	type ChatSnapshotOptions,
	type ChatState,
	type ChatView,
	type ClosedDmMap,
	type CommandEnv,
	type Conversation,
	type Sidebar
} from '$lib/modules/messaging';
import type { OrgSnapshot } from '$lib/proto';
import type { ChatApi } from '../../api';
import { linkedThreadIn, urlLocation } from '../../helpers';
import type { ChatLoadResult } from './chat-loader';
import type { ChatAccepted, ChatLocation, ChatPanelKind, PendingMessage } from '../../types';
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
		projects: (snapshot.projects ?? [])
			.filter((p) => !p.archived)
			.map((p) => ({
				id: p.id,
				name: p.name,
				ownerTeamId: snapshot.project_teams?.find((pt) => pt.project_id === p.id)?.team_id
			})),
		teams: snapshot.teams.map((t) => ({ id: t.id, name: t.name })),
		members: ctx.members,
		conversationTitle:
			conversation && chatState ? titleOf(conversation, ctx, ctx.actor) : 'this conversation',
		defaultProjectId:
			conversation?.auto?.type === 'project' ? conversation.auto.project_id : undefined,
		conversationId: conversation?.id,
		conversationKind: conversation?.kind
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
	showPins: boolean,
	showFiles = false
): ChatPanelKind | undefined {
	if (!conversation) return undefined;
	if (shownRoot) return 'thread';
	if (showMembers) return 'members';
	if (showFiles) return 'files';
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

/** Returns DM IDs currently hidden from the rail, excluding any auto-reopened by newer activity. */
export function activeClosedDmIds(
	closedDms: ClosedDmMap,
	chatState: ChatState | undefined
): Set<string> {
	const out = new Set<string>();
	const ids = Object.keys(closedDms);
	if (!ids.length) return out;
	const byId = new Map((chatState?.conversations ?? []).map((c) => [c.id, c]));
	const messages = chatState?.messages ?? [];
	for (const id of ids) {
		const conv = byId.get(id);
		if (!conv || !shouldAutoReopenClosedDm(closedDms[id], conversationWatermark(conv, messages))) {
			out.add(id);
		}
	}
	return out;
}

/** Picks the fallback view when the currently open DM is closed (prefers `#general`). */
export function nextViewAfterCloseDm(
	bar: Sidebar | undefined,
	closedId: string,
	closedIds: ReadonlySet<string>
): ChatView {
	const general = bar?.channels.find((r) => r.conversation.auto?.type === 'general');
	if (general) return { type: 'conversation', id: general.conversation.id };
	const firstChannel = bar?.channels[0];
	if (firstChannel) return { type: 'conversation', id: firstChannel.conversation.id };
	const nextDm = bar?.dms.find(
		(r) => r.conversation.id !== closedId && !closedIds.has(r.conversation.id)
	);
	return nextDm ? { type: 'conversation', id: nextDm.conversation.id } : { type: 'mentions' };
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

async function finishAcceptedPending(
	p: PendingMessage,
	accepted: ChatAccepted,
	reconcileAccepted: ((p: PendingMessage, accepted: ChatAccepted) => boolean) | undefined,
	reload: () => Promise<ChatLoadResult>,
	isActive?: () => boolean
): Promise<string | undefined> {
	if (isActive && !isActive()) return undefined;
	const deliveredId = accepted.id ?? p.change_id;
	p.delivered_id = deliveredId;
	if (reconcileAccepted) {
		if (!reconcileAccepted(p, accepted)) return undefined;
		p.status = 'delivered';
		// Sync server-authoritative fields in the background without blocking visual settle.
		void reload();
		return deliveredId;
	}
	// Fallback when no in-place snapshot handler is wired: keep the row until reload holds the server copy.
	p.status = (await reload()) === 'ok' ? 'unknown' : 'delivered';
	return deliveredId;
}

export async function deliverPendingMessage(input: {
	chatApi: ChatApi;
	organizationId: string;
	p: PendingMessage;
	retry: boolean;
	retryButton?: HTMLElement;
	focusPlace: () => string;
	/** Returns false after unmount or organization switch so stale callbacks never touch active state or caches. */
	isActive?: () => boolean;
	/** Reconciles the accepted message silently into the live snapshot; returns true when settled in place. */
	reconcileAccepted?: (p: PendingMessage, accepted: ChatAccepted) => boolean;
	/** How the read ended: ok (its snapshot is on screen), superseded by a newer read, or failed. */
	reload: () => Promise<ChatLoadResult>;
	listEl: () => HTMLElement | undefined;
}): Promise<void> {
	const { p } = input;
	const origin = input.retry && typeof document !== 'undefined' ? document.activeElement : null;
	const area = (input.retryButton ?? origin)?.closest('[data-focus-scope]');
	const place = input.focusPlace();
	let deliveredId: string | undefined;
	p.status = 'sending';
	p.error = undefined;
	try {
		const accepted = await input.chatApi.command(input.organizationId, {
			method: 'msg.send',
			change_id: p.change_id,
			conversation_id: p.conversation_id,
			thread_root_id: p.thread_root_id,
			also_in_channel: p.also_in_channel,
			kind: p.announcementReason ? 'announcement' : 'msg',
			reason: p.announcementReason,
			body: p.body,
			attachments: p.attachments.length ? p.attachments : undefined,
			attachment_ids: p.attachment_ids?.length ? p.attachment_ids : undefined
		} satisfies ChatCall);
		deliveredId = await finishAcceptedPending(
			p,
			accepted,
			input.reconcileAccepted,
			input.reload,
			input.isActive
		);
	} catch (e) {
		if (input.isActive && !input.isActive()) return;
		const error = toAppError(e);
		if (error.code === 'unavailable') {
			// Auto-check once before surfacing unconfirmed status so lost ACKs reconcile silently
			// and unrecorded sends surface Retry directly.
			try {
				const known = await input.chatApi.status(input.organizationId, p.change_id);
				if (input.isActive && !input.isActive()) return;
				if (known.state === 'applied') {
					deliveredId = await finishAcceptedPending(
						p,
						known.accepted,
						input.reconcileAccepted,
						input.reload,
						input.isActive
					);
				} else {
					p.status = 'failed';
					p.error = 'the office has no record of it. Retry sends it once.';
				}
			} catch {
				if (input.isActive && !input.isActive()) return;
				p.status = 'unknown';
			}
		} else {
			p.status = 'failed';
			p.error = error.message;
		}
	}
	if (input.isActive && !input.isActive()) return;
	if (origin) {
		await restoreTemporaryFocus(
			origin,
			place,
			input.focusPlace,
			() =>
				area?.querySelector<HTMLElement>(
					`[data-id="${CSS.escape(deliveredId ?? `pending-${p.key}`)}"]`
				) ?? null,
			input.listEl
		);
	}
}

export async function checkPendingMessageStatus(input: {
	chatApi: ChatApi;
	organizationId: string;
	p: PendingMessage;
	isActive?: () => boolean;
	reconcileAccepted?: (p: PendingMessage, accepted: ChatAccepted) => boolean;
	/** How the read ended: ok (its snapshot is on screen), superseded by a newer read, or failed. */
	reload: () => Promise<ChatLoadResult>;
}): Promise<void> {
	const { p } = input;
	p.status = 'checking';
	try {
		const known = await input.chatApi.status(input.organizationId, p.change_id);
		if (input.isActive && !input.isActive()) return;
		if (known.state === 'applied') {
			const settled = await finishAcceptedPending(
				p,
				known.accepted,
				input.reconcileAccepted,
				input.reload,
				input.isActive
			);
			if (settled) toast.success('Delivered.');
		} else {
			p.status = 'failed';
			p.error = 'the office has no record of it. Retry sends it once.';
		}
	} catch {
		if (input.isActive && !input.isActive()) return;
		p.status = 'unknown';
	}
}
