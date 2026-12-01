import { describe, expect, it, vi } from 'vitest';
import type { ChatSnapshot } from '$lib/modules/messaging/types';
import type { ChatApi } from '../../api';
import { createChatSnapshotLoader } from './chat-loader';

function fakeSnap(rev: string): ChatSnapshot {
	return {
		organization_id: 'org-1',
		conversations: [],
		messages: [],
		version: rev
	} as unknown as ChatSnapshot;
}

describe('createChatSnapshotLoader', () => {
	it('discards an old linked thread if the URL changes before the initial snapshot', async () => {
		let finishOld!: (snapshot: ChatSnapshot) => void;
		let rootId = 'old';
		const current = fakeSnap('new');
		const snapshot = vi
			.fn<ChatApi['snapshot']>()
			.mockImplementationOnce(() => new Promise((resolve) => (finishOld = resolve)))
			.mockResolvedValueOnce(current);
		const onSnapshot = vi.fn();
		const loader = createChatSnapshotLoader({
			chatApi: { snapshot },
			getOrganizationId: () => 'org-1',
			getLinkedThread: () => ({ conversationId: 'conversation', rootId }),
			hasSnapshot: () => false,
			onSnapshot,
			onError: vi.fn()
		});
		const loading = loader.load();
		rootId = 'new';
		finishOld(fakeSnap('old'));
		await expect(loading).resolves.toBe(true);
		expect(snapshot.mock.calls.map(([, , link]) => link?.rootId)).toEqual(['old', 'new']);
		expect(onSnapshot).toHaveBeenCalledExactlyOnceWith(current, expect.any(String));
	});

	it('reports scoped refusals during a failed refresh and fences an aborted refusal', async () => {
		let deliverStaleRefusal!: (id: string) => void;
		let finishOld!: (value: ChatSnapshot) => void;
		const snapshot = vi
			.fn<ChatApi['snapshot']>()
			.mockImplementationOnce((_org, _signal, _link, onDenied) => {
				deliverStaleRefusal = onDenied!;
				return new Promise((resolve) => (finishOld = resolve));
			})
			.mockImplementationOnce(async (_org, _signal, _link, onDenied) => {
				onDenied?.('denied');
				throw new Error('Unrelated read failed');
			});
		const onConversationDenied = vi.fn();
		const onSnapshot = vi.fn();
		const onError = vi.fn();
		const loader = createChatSnapshotLoader({
			chatApi: { snapshot },
			getOrganizationId: () => 'org-1',
			hasSnapshot: () => true,
			onConversationDenied,
			onSnapshot,
			onError
		});
		const old = loader.load();
		await expect(loader.load()).resolves.toBe(false);
		deliverStaleRefusal('stale');
		finishOld(fakeSnap('old'));
		await expect(old).resolves.toBe(false);
		expect(onConversationDenied).toHaveBeenCalledExactlyOnceWith('denied');
		expect(onSnapshot).not.toHaveBeenCalled();
		expect(onError).not.toHaveBeenCalled();
	});

	it('ignores out-of-order stale snapshots and cancels on dispose', async () => {
		let resolveFirst!: (s: ChatSnapshot) => void;
		let resolveSecond!: (s: ChatSnapshot) => void;
		const signals: (AbortSignal | undefined)[] = [];
		const snapshot = vi
			.fn<ChatApi['snapshot']>()
			.mockImplementationOnce((_orgId, signal) => {
				signals.push(signal);
				return new Promise((r) => (resolveFirst = r));
			})
			.mockImplementationOnce((_orgId, signal) => {
				signals.push(signal);
				return new Promise((r) => (resolveSecond = r));
			});

		const received: ChatSnapshot[] = [];
		const loader = createChatSnapshotLoader({
			chatApi: { snapshot },
			getOrganizationId: () => 'org-1',
			hasSnapshot: () => received.length > 0,
			onSnapshot: (s) => received.push(s),
			onError: vi.fn(),
			debounceMs: 10
		});

		const p1 = loader.load();
		expect(signals[0]?.aborted).toBe(false);
		const p2 = loader.load();
		// Starting a newer load aborts the superseded in-flight request's AbortSignal.
		expect(signals[0]?.aborted).toBe(true);
		expect(signals[1]?.aborted).toBe(false);
		resolveSecond(fakeSnap('v2'));
		await p2;
		resolveFirst(fakeSnap('v1'));
		await p1;

		expect(received).toHaveLength(1);
		expect((received[0] as unknown as { version: string }).version).toBe('v2');

		loader.dispose();
		loader.scheduleLiveReload();
		await new Promise((r) => setTimeout(r, 25));
		expect(snapshot).toHaveBeenCalledTimes(2);
	});
});
