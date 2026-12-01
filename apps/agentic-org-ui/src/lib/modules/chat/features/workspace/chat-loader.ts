import type { ChatSnapshot } from '$lib/modules/messaging/types';
import type { LinkedChatThread } from '$lib/modules/messaging/api';
import { toAppError } from '$lib/proto';
import type { ChatApi } from '../../api';

export interface ChatSnapshotLoader {
	load: () => Promise<boolean>;
	scheduleLiveReload: () => void;
	dispose: () => void;
}

/**
 * Monotonic, debounced snapshot loader for ChatWorkspace (P1-5, TASK-226).
 * Prevents out-of-order responses and post-unmount state writes.
 */
export function createChatSnapshotLoader(opts: {
	chatApi: Pick<ChatApi, 'snapshot'>;
	getOrganizationId: () => string;
	getLinkedThread?: () => LinkedChatThread | undefined;
	hasSnapshot: () => boolean;
	onSnapshot: (snapshot: ChatSnapshot, nowIso: string) => void;
	onConversationDenied?: (id: string) => void;
	onError: (message: string) => void;
	onCheckingLinkedThread?: (checking: boolean) => void;
	debounceMs?: number;
}): ChatSnapshotLoader {
	let destroyed = false;
	let loadGen = 0;
	let debounceTimer: ReturnType<typeof setTimeout> | undefined;
	let activeAbort: AbortController | undefined;

	async function load(): Promise<boolean> {
		if (destroyed) return false;
		activeAbort?.abort();
		const controller = new AbortController();
		activeAbort = controller;
		const gen = ++loadGen;
		const orgId = opts.getOrganizationId();
		const linkedThread = opts.getLinkedThread?.();
		opts.onCheckingLinkedThread?.(linkedThread !== undefined);
		const isCurrent = () =>
			!destroyed &&
			!controller.signal.aborted &&
			gen === loadGen &&
			orgId === opts.getOrganizationId();
		const routeChanged = () => {
			const currentThread = opts.getLinkedThread?.();
			return (
				linkedThread?.conversationId !== currentThread?.conversationId ||
				linkedThread?.rootId !== currentThread?.rootId
			);
		};
		try {
			const nowIso = new Date().toISOString();
			const snap = await opts.chatApi.snapshot(orgId, controller.signal, linkedThread, (id) => {
				if (isCurrent()) opts.onConversationDenied?.(id);
			});
			if (!isCurrent()) return false;
			if (routeChanged()) return load();
			opts.onSnapshot(snap, nowIso);
			return true;
		} catch (e) {
			if (!isCurrent()) return false;
			if (routeChanged()) return load();
			if (!opts.hasSnapshot()) opts.onError(toAppError(e).message);
			return false;
		} finally {
			if (activeAbort === controller) {
				activeAbort = undefined;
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
		activeAbort?.abort();
		activeAbort = undefined;
		clearTimeout(debounceTimer);
		debounceTimer = undefined;
	}

	return { load, scheduleLiveReload, dispose };
}
