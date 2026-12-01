import { describe, expect, it, vi } from 'vitest';
import type { ChatSnapshot } from '$lib/modules/messaging/types';
import type { ChatApi } from '../../api';
import { linkedThreadIn } from '../../helpers';
import { createChatSnapshotLoader } from './chat-loader';
import { linkedThreadErrorFor } from './chat-workspace-helpers';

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
			getSnapshot: () => undefined,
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

	it('restarts an in-flight linked read when its message anchor changes within the same thread', async () => {
		let search = '?c=conv&thread=root&m=older-message';
		const stale = Promise.withResolvers<ChatSnapshot>();
		const current = fakeSnap('second anchor');
		const snapshot = vi
			.fn<ChatApi['snapshot']>()
			.mockReturnValueOnce(stale.promise)
			.mockResolvedValueOnce(current);
		const onSnapshot = vi.fn();
		const loader = createChatSnapshotLoader({
			chatApi: { snapshot },
			getOrganizationId: () => 'org-1',
			getLinkedThread: () => linkedThreadIn(search),
			getSnapshot: () => undefined,
			onSnapshot,
			onError: vi.fn()
		});
		const loading = loader.load();
		search = '?c=conv&thread=root&m=newer-message';
		stale.resolve(fakeSnap('first anchor'));
		await expect(loading).resolves.toBe(true);
		expect(snapshot.mock.calls.map(([, , link]) => link?.messageId)).toEqual([
			'older-message',
			'newer-message'
		]);
		expect(onSnapshot).toHaveBeenCalledExactlyOnceWith(current, expect.any(String));
	});

	it('keeps Retry scoped to the exact message anchor in a held thread', () => {
		const error = {
			conversationId: 'conv',
			rootId: 'root',
			messageId: 'first',
			message: 'Office busy'
		};
		expect(linkedThreadErrorFor(error, '?c=conv&thread=root&m=first')).toBe('Office busy');
		expect(linkedThreadErrorFor(error, '?c=conv&thread=root&m=second')).toBeUndefined();
		expect(linkedThreadErrorFor(error, '?c=conv&thread=root')).toBeUndefined();
	});

	it('reports scoped refusals during a failed refresh and fences an aborted refusal', async () => {
		let deliverStaleRefusal!: (id: string) => void;
		let finishOld!: (value: ChatSnapshot) => void;
		const current = fakeSnap('current');
		const snapshot = vi
			.fn<ChatApi['snapshot']>()
			.mockResolvedValueOnce(current)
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
			getSnapshot: () => current,
			onConversationDenied,
			onSnapshot,
			onError
		});
		await expect(loader.load()).resolves.toBe(true);
		onSnapshot.mockClear();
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
			getSnapshot: () => received.at(-1),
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
