import type { ChatSnapshot, ChatSnapshotOptions, LinkedChatThread } from '$lib/modules/messaging';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import type { FeedPositions } from '$lib/platform/http/event-cursor';
import { toAppError } from '$lib/proto';
import type { ChatApi } from '../../api';
import { findChatThreadRoot, needsLinkedThread } from './chat-linked-thread';
import { removeChatConversation, retainChatHistory } from './chat-snapshot';

/** How a snapshot read ended: it is what the screen shows, a newer read replaced it, or it failed. */
export type ChatLoadResult = 'ok' | 'superseded' | 'failed';

export interface ChatSnapshotLoader {
	load: () => Promise<ChatLoadResult>;
	scheduleLiveReload: () => void;
	dispose: () => void;
}

/**
 * Monotonic, debounced snapshot loader for ChatWorkspace (P1-5, TASK-226).
 * Prevents out-of-order responses and post-unmount state writes. Owns the live subscription: it opens after the
 * organization's first settled load, from that load's positions (cursorless after a failure), so nothing committed
 * during the load is missed and nothing reloads without a change.
 */
export function createChatSnapshotLoader(opts: {
	chatApi: Pick<ChatApi, 'snapshot' | 'subscribe' | 'subscribeConversationDenials'>;
	getOrganizationId: () => string;
	getLinkedThread?: () => LinkedChatThread | undefined;
	getHistoryTarget?: () => ChatSnapshotOptions | undefined;
	getSnapshot: () => ChatSnapshot | undefined;
	onSnapshot: (snapshot: ChatSnapshot, nowIso: string) => void;
	onConversationDenied?: (id: string) => void;
	onError: (message: string) => void;
	onCheckingLinkedThread?: (checking: boolean) => void;
	/** Monotonic auth session generation so in-place re-login re-subscribes to conversation denials. */
	getSessionGeneration?: () => number;
	/** Whether an authenticated browser session is active; gates denial subscriptions across sign-out/re-login. */
	isSignedIn?: () => boolean;
	/** Notifies when auth session state changes so an open Chat re-subscribes immediately after re-login. */
	onSessionChanged?: (listener: () => void) => () => void;
	debounceMs?: number;
}): ChatSnapshotLoader {
	let destroyed = false;
	let loadGen = 0;
	let snapshotOrg: string | undefined = opts.getSnapshot() ? opts.getOrganizationId() : undefined;
	let debounceTimer: ReturnType<typeof setTimeout> | undefined;
	let activeAbort: AbortController | undefined;
	let denialOrg: string | undefined;
	let denialSubscription: { orgId: string; sessionKey: string; stop: () => void } | undefined;
	let activeDenials: Set<string> | undefined;
	let live: { orgId: string; stop: () => void } | undefined;
	const watching = new AbortController();
	const currentSessionGeneration = () =>
		opts.getSessionGeneration ? opts.getSessionGeneration() : appSession.sessionGeneration;
	const currentSignedOut = () =>
		opts.isSignedIn ? !opts.isSignedIn() : appSession.state.kind === 'signed-out';
	const currentSessionKey = () =>
		opts.getSessionGeneration || opts.isSignedIn
			? `${currentSessionGeneration()}:${currentSignedOut() ? 'out' : 'in'}`
			: `${appSession.sessionGeneration}:${appSession.state.kind}:${appSession.callerScope ?? ''}`;
	const subscribeSessionChanges =
		opts.onSessionChanged ?? ((listener) => appSession.onStateChanged(() => listener()));
	const stopSessionWatch = subscribeSessionChanges(() => {
		if (destroyed || !denialOrg) return;
		subscribeConversationDenials(denialOrg);
	});
	// Some changes publish no stream frame (read state, mute, channel membership); a return to the tab catches them.
	globalThis.document?.addEventListener(
		'visibilitychange',
		() => document.visibilityState === 'visible' && scheduleLiveReload(),
		{ signal: watching.signal }
	);

	function listen(orgId: string, positions: FeedPositions | undefined) {
		if (live?.orgId === orgId) return;
		live = { orgId, stop: opts.chatApi.subscribe(orgId, positions, scheduleLiveReload) };
	}

	function withdraw(id: string) {
		if (activeDenials?.has(id)) return;
		activeDenials?.add(id);
		opts.onConversationDenied?.(id);
	}

	function subscribeConversationDenials(orgId: string) {
		denialOrg = orgId;
		if (currentSignedOut()) {
			denialSubscription?.stop();
			denialSubscription = undefined;
			return;
		}
		const sessionKey = currentSessionKey();
		if (denialSubscription?.orgId === orgId && denialSubscription.sessionKey === sessionKey) return;
		denialSubscription?.stop();
		const stop = opts.chatApi.subscribeConversationDenials?.(orgId, (id) => {
			if (!destroyed && orgId === opts.getOrganizationId() && sessionKey === currentSessionKey()) {
				withdraw(id);
			}
		});
		denialSubscription = stop ? { orgId, sessionKey, stop } : undefined;
	}

	async function load(): Promise<ChatLoadResult> {
		if (destroyed) return 'superseded';
		activeAbort?.abort();
		const controller = new AbortController();
		activeAbort = controller;
		const gen = ++loadGen;
		const orgId = opts.getOrganizationId();
		if (live && live.orgId !== orgId) {
			live.stop();
			live = undefined;
		}
		const denied = new Set<string>();
		activeDenials = denied;
		subscribeConversationDenials(orgId);
		const linkedThread = opts.getLinkedThread?.();
		const historyTarget = opts.getHistoryTarget?.();
		const previous = () => (snapshotOrg === orgId ? opts.getSnapshot() : undefined);
		opts.onCheckingLinkedThread?.(linkedThread !== undefined);
		const isCurrent = () =>
			!destroyed &&
			!controller.signal.aborted &&
			gen === loadGen &&
			orgId === opts.getOrganizationId();
		const routeChanged = () => {
			const currentThread = opts.getLinkedThread?.();
			const currentTarget = opts.getHistoryTarget?.();
			return (
				linkedThread?.conversationId !== currentThread?.conversationId ||
				linkedThread?.rootId !== currentThread?.rootId ||
				linkedThread?.messageId !== currentThread?.messageId ||
				historyTarget?.activeConversationId !== currentTarget?.activeConversationId ||
				historyTarget?.historyScope !== currentTarget?.historyScope
			);
		};
		try {
			const nowIso = new Date().toISOString();
			let snap = await opts.chatApi.snapshot(
				orgId,
				controller.signal,
				linkedThread,
				(id) => {
					if (isCurrent()) withdraw(id);
				},
				previous()?.listedConversationIds,
				historyTarget
			);
			if (!isCurrent()) return 'superseded';
			if (routeChanged()) return load();
			for (const id of denied) snap = removeChatConversation(snap, id);
			let next = retainChatHistory(previous(), snap, linkedThread);
			// A failed thread read says nothing about a thread the new state already holds.
			if (
				next.linkedThreadError &&
				linkedThread &&
				!needsLinkedThread(
					next.state,
					findChatThreadRoot(next.state, linkedThread.conversationId, linkedThread.rootId),
					linkedThread
				)
			)
				next = { ...next, linkedThreadError: undefined };
			snapshotOrg = orgId;
			opts.onSnapshot(next, nowIso);
			listen(orgId, snap.positions);
			return 'ok';
		} catch (e) {
			if (!isCurrent()) return 'superseded';
			if (routeChanged()) return load();
			listen(orgId, undefined);
			const message = toAppError(e).message;
			const retained = previous();
			if (!retained) opts.onError(message);
			else if (
				linkedThread &&
				!denied.has(linkedThread.conversationId) &&
				// A refresh failure says nothing about a thread the held state already shows.
				needsLinkedThread(
					retained.state,
					findChatThreadRoot(retained.state, linkedThread.conversationId, linkedThread.rootId),
					linkedThread
				)
			)
				opts.onSnapshot(
					{
						...retained,
						linkedThreadError: { ...linkedThread, message }
					},
					new Date().toISOString()
				);
			return 'failed';
		} finally {
			if (activeAbort === controller) {
				activeAbort = undefined;
				activeDenials = undefined;
				opts.onCheckingLinkedThread?.(false);
			}
		}
	}

	function scheduleLiveReload(): void {
		if (destroyed) return;
		clearTimeout(debounceTimer);
		debounceTimer = setTimeout(() => {
			debounceTimer = undefined;
			void load();
		}, opts.debounceMs ?? 150);
	}

	function dispose(): void {
		destroyed = true;
		loadGen++;
		watching.abort();
		stopSessionWatch?.();
		activeAbort?.abort();
		activeAbort = undefined;
		activeDenials = undefined;
		denialOrg = undefined;
		denialSubscription?.stop();
		denialSubscription = undefined;
		live?.stop();
		live = undefined;
		clearTimeout(debounceTimer);
		debounceTimer = undefined;
	}

	return { load, scheduleLiveReload, dispose };
}
