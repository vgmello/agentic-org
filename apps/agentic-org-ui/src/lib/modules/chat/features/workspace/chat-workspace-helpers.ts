import { tick } from 'svelte';
import { toast } from 'svelte-sonner';
import type { LinkedChatThread } from '$lib/modules/messaging/api';
import { toAppError } from '$lib/proto';
import {
	locate,
	repliesTo,
	type ChatCall,
	type ChatMessage,
	type ChatSnapshot,
	type ChatState,
	type ChatView
} from '$lib/modules/messaging';
import type { ChatApi } from '../../api';
import type { ChatLocation, PendingMessage } from '../../types';
import { linkedThreadIn } from '../../helpers';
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

export function findChatThreadRoot(
	state: ChatState | undefined,
	conversation: string | undefined,
	root: string | undefined
): ChatMessage | undefined {
	if (!conversation || !root) return undefined;
	return state?.messages.find(
		(message) =>
			message.id === root && message.conversation_id === conversation && !message.thread_root_id
	);
}

export function needsLinkedThread(
	state: ChatState,
	root: ChatMessage | undefined,
	thread: LinkedChatThread | undefined
): boolean {
	if (!thread) return false;
	if (!root) return true;
	const messageId = thread.messageId;
	return Boolean(
		messageId &&
		messageId !== root.id &&
		!state.messages.some(
			(message) =>
				message.id === messageId &&
				message.conversation_id === thread.conversationId &&
				message.thread_root_id === thread.rootId
		)
	);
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

export function linkedThreadErrorFor(
	error: ChatSnapshot['linkedThreadError'],
	search: string
): string | undefined {
	const thread = linkedThreadIn(search);
	return thread &&
		error?.conversationId === thread.conversationId &&
		error.rootId === thread.rootId &&
		error.messageId === thread.messageId
		? error.message
		: undefined;
}

export function retainChatHistory(
	previous: ChatSnapshot | undefined,
	next: ChatSnapshot,
	thread?: LinkedChatThread
): ChatSnapshot {
	const errors = next.historyErrors;
	if (!previous || !errors) return next;
	const { state } = next;
	const visible = new Set(state.conversations.map(({ id }) => id));
	const fresh = new Set(state.messages.map(({ id }) => id));
	const carried = previous.state.messages.filter((message) => {
		const id = message.conversation_id;
		if (!visible.has(id) || !Object.hasOwn(errors, id) || fresh.has(message.id)) return false;
		return (
			next.linkedThreadError ||
			thread?.conversationId !== id ||
			(message.thread_root_id ?? message.id) !== thread.rootId
		);
	});
	const readAt = { ...state.read_at };
	for (const id of Object.keys(errors)) {
		if (visible.has(id) && !readAt[id] && previous.state.read_at[id])
			readAt[id] = previous.state.read_at[id];
	}
	const carriedSenders = new Set(carried.map((message) => message.from));
	const directory = new Map((next.directory ?? []).map((member) => [member.id, member]));
	for (const member of previous.directory ?? []) {
		if (carriedSenders.has(member.id) && !directory.has(member.id))
			directory.set(member.id, member);
	}
	return {
		...next,
		directory: [...directory.values()],
		state: {
			...state,
			seq: Math.max(state.seq, previous.state.seq),
			messages: [...carried, ...state.messages],
			read_at: readAt
		}
	};
}

export function removeChatConversation(snapshot: ChatSnapshot, id: string): ChatSnapshot {
	const state = snapshot.state;
	const readAt = { ...state.read_at };
	delete readAt[id];
	const historyErrors = { ...snapshot.historyErrors };
	delete historyErrors[id];
	return {
		...snapshot,
		listedConversationIds: snapshot.listedConversationIds?.filter((item) => item !== id),
		historyErrors,
		linkedThreadError:
			snapshot.linkedThreadError?.conversationId === id ? undefined : snapshot.linkedThreadError,
		state: {
			...state,
			conversations: state.conversations.filter((item) => item.id !== id),
			messages: state.messages.filter((item) => item.conversation_id !== id),
			mutes: state.mutes.filter((item) => item.conversation_id !== id),
			typing: state.typing.filter((item) => item.conversation_id !== id),
			read_at: readAt,
			applied: Object.fromEntries(
				Object.entries(state.applied).filter(([, receipt]) => receipt.conversation_id !== id)
			)
		}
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
	ownerId: string
): string | undefined {
	if (!readMarker || !shown) return undefined;
	return shown.find((m) => m.from !== ownerId && m.created_at > readMarker)?.id;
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
	removePending: (key: number) => void;
	reload: () => Promise<void>;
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
		input.removePending(p.key);
		await input.reload();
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
	removePending: (key: number) => void;
	reload: () => Promise<void>;
}): Promise<void> {
	const { p } = input;
	p.status = 'checking';
	try {
		const known = await input.chatApi.status(input.organizationId, p.change_id);
		if (known.state === 'applied') {
			input.removePending(p.key);
			await input.reload();
			toast.success('Delivered.');
		} else {
			p.status = 'failed';
			p.error = 'the office has no record of it. Retry sends it once.';
		}
	} catch {
		p.status = 'unknown';
	}
}
