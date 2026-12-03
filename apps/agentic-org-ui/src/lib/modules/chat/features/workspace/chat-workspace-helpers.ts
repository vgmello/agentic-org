import { tick } from 'svelte';
import { toast } from 'svelte-sonner';
import { toAppError } from '$lib/proto';
import {
	locate,
	repliesTo,
	type ChatCall,
	type ChatMessage,
	type ChatState,
	type ChatView
} from '$lib/modules/messaging';
import type { ChatApi } from '../../api';
import type { ChatLoadResult } from './chat-loader';
import type { ChatLocation, PendingMessage } from '../../types';
import { scrollMessageBelowStickyHeader } from './chat-scroll';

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
	p.status = 'sending';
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
		deliveredId = accepted.id;
		p.delivered_id = accepted.id;
		// The snapshot drops the row once it holds the server copy. The office accepted the send, so a failed or
		// superseded read (whose newer read may itself fail) is only our refresh failing: the row is delivered, never
		// stuck on "Sending…". A finished read without the message stays unconfirmed.
		p.status = (await input.reload()) === 'ok' ? 'unknown' : 'delivered';
	} catch (e) {
		const error = toAppError(e);
		if (error.code === 'unavailable') p.status = 'unknown';
		else {
			p.status = 'failed';
			p.error = error.message;
		}
	}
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
	/** How the read ended: ok (its snapshot is on screen), superseded by a newer read, or failed. */
	reload: () => Promise<ChatLoadResult>;
}): Promise<void> {
	const { p } = input;
	p.status = 'checking';
	try {
		const known = await input.chatApi.status(input.organizationId, p.change_id);
		if (known.state === 'applied') {
			p.delivered_id = known.accepted.id;
			// A failed reload must not leave "Checking status…" beside the toast: the office confirmed delivery.
			const read = await input.reload();
			p.status = read === 'ok' ? 'unknown' : 'delivered';
			toast.success('Delivered.');
		} else {
			p.status = 'failed';
			p.error = 'the office has no record of it. Retry sends it once.';
		}
	} catch {
		p.status = 'unknown';
	}
}
