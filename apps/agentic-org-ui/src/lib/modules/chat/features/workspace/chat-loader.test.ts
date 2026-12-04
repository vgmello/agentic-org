import { describe, expect, it, vi } from 'vitest';
import { createHttpChatApi } from '$lib/modules/messaging/http-api';
import { emptyChat } from '$lib/modules/messaging/rules';
import type { ChatSnapshot } from '$lib/modules/messaging/types';
import type { ChatApi } from '../../api';
import { linkedThreadIn } from '../../helpers';
import { createChatSnapshotLoader } from './chat-loader';
import { linkedThreadErrorFor } from './chat-linked-thread';
import { removeChatConversation } from './chat-snapshot';
import { buildChatPlaceUrl } from './chat-workspace-helpers';

function fakeSnap(rev: string): ChatSnapshot {
	return {
		organization_id: 'org-1',
		conversations: [],
		messages: [],
		version: rev
	} as unknown as ChatSnapshot;
}

const noSubscribe = () => () => {};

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
			chatApi: { snapshot, subscribe: noSubscribe },
			getOrganizationId: () => 'org-1',
			getLinkedThread: () => ({ conversationId: 'conversation', rootId }),
			getSnapshot: () => undefined,
			onSnapshot,
			onError: vi.fn()
		});
		const loading = loader.load();
		rootId = 'new';
		finishOld(fakeSnap('old'));
		await expect(loading).resolves.toBe('ok');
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
			chatApi: { snapshot, subscribe: noSubscribe },
			getOrganizationId: () => 'org-1',
			getLinkedThread: () => linkedThreadIn(search),
			getSnapshot: () => undefined,
			onSnapshot,
			onError: vi.fn()
		});
		const loading = loader.load();
		search = '?c=conv&thread=root&m=newer-message';
		stale.resolve(fakeSnap('first anchor'));
		await expect(loading).resolves.toBe('ok');
		expect(snapshot.mock.calls.map(([, , link]) => link?.messageId)).toEqual([
			'older-message',
			'newer-message'
		]);
		expect(onSnapshot).toHaveBeenCalledExactlyOnceWith(current, expect.any(String));
	});

	it('writes exact focus only when normalizing a message into its thread', () => {
		const url = new URL('https://ui.test/chat?m=reply&source=inbox&q=notes');
		const view = { type: 'conversation', id: 'conv' } as const;
		const normalized = buildChatPlaceUrl(url, view, 'root', 'notes', 'reply', true);
		expect(Object.fromEntries(normalized.searchParams)).toEqual({
			c: 'conv',
			thread: 'root',
			m: 'reply',
			focus: 'message',
			q: 'notes',
			source: 'inbox'
		});
		const explicitThread = buildChatPlaceUrl(normalized, view, 'root', '', 'other-reply');
		expect(Object.fromEntries(explicitThread.searchParams)).toEqual({
			c: 'conv',
			thread: 'root',
			m: 'other-reply',
			source: 'inbox'
		});
		const conversation = buildChatPlaceUrl(normalized, view, undefined, '');
		expect(Object.fromEntries(conversation.searchParams)).toEqual({
			c: 'conv',
			source: 'inbox'
		});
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

	it('keeps the composer when a refresh fails while the open thread is already held', async () => {
		const root = {
			id: 'root',
			conversation_id: 'conv',
			from: 'sender',
			kind: 'msg',
			body: 'root',
			created_at: '2026-11-25T13:00:00Z'
		} as const;
		const held: ChatSnapshot = {
			sample: false,
			office_running: true,
			state: { ...emptyChat(), messages: [root] },
			listedConversationIds: ['conv']
		};
		let snap: ChatSnapshot | undefined;
		const snapshot = vi
			.fn<ChatApi['snapshot']>()
			.mockResolvedValueOnce(held)
			.mockRejectedValue(new Error('Office busy'));
		const onSnapshot = vi.fn((next: ChatSnapshot) => (snap = next));
		const loader = createChatSnapshotLoader({
			chatApi: { snapshot, subscribe: noSubscribe },
			getOrganizationId: () => 'org-1',
			getLinkedThread: () => linkedThreadIn('?c=conv&thread=root'),
			getSnapshot: () => snap,
			onSnapshot,
			onError: vi.fn()
		});
		await expect(loader.load()).resolves.toBe('ok');
		onSnapshot.mockClear();
		await expect(loader.load()).resolves.toBe('failed');
		expect(onSnapshot).not.toHaveBeenCalled();
		expect(snap?.linkedThreadError).toBeUndefined();
	});

	it('keeps the composer when a refresh lists but cannot read the already held thread', async () => {
		let failing = false;
		const ok = (result: unknown) => ({ status: 200, body: { result } });
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'conv' }] })
						: ok({ channels: [] }),
				submit: async () =>
					failing
						? { status: 503, body: {} }
						: ok({ messages: [{ id: 'root', conversation_id: 'conv' }] })
			}
		});
		let snap: ChatSnapshot | undefined;
		const loader = createChatSnapshotLoader({
			chatApi: api,
			getOrganizationId: () => 'org-1',
			getLinkedThread: () => linkedThreadIn('?c=conv&thread=root'),
			getSnapshot: () => snap,
			onSnapshot: (next) => (snap = next),
			onError: vi.fn()
		});
		await expect(loader.load()).resolves.toBe('ok');
		failing = true;
		await expect(loader.load()).resolves.toBe('ok');
		expect(snap?.historyErrors).toHaveProperty('conv');
		expect(snap?.state.messages.map(({ id }) => id)).toEqual(['root']);
		expect(snap?.linkedThreadError).toBeUndefined();
		loader.dispose();
	});

	it('keeps a held older thread when only its thread page fails on refresh', async () => {
		let failing = false;
		const ok = (result: unknown) => ({ status: 200, body: { result } });
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'conv' }] })
						: ok({ channels: [] }),
				submit: async (_path, body) => {
					if (!(body as { thread_id?: string }).thread_id)
						return ok({ messages: [{ id: 'newer', conversation_id: 'conv' }] });
					if (failing) return { status: 503, body: {} };
					return ok({
						messages: [
							{ id: 'root', conversation_id: 'conv' },
							{ id: 'reply', conversation_id: 'conv', thread_id: 'root' }
						]
					});
				}
			}
		});
		let snap: ChatSnapshot | undefined;
		const loader = createChatSnapshotLoader({
			chatApi: api,
			getOrganizationId: () => 'org-1',
			getLinkedThread: () => linkedThreadIn('?c=conv&thread=root'),
			getSnapshot: () => snap,
			onSnapshot: (next) => (snap = next),
			onError: vi.fn()
		});
		await expect(loader.load()).resolves.toBe('ok');
		failing = true;
		await expect(loader.load()).resolves.toBe('ok');
		expect(snap?.historyErrors).toBeUndefined();
		expect(snap?.state.messages.map(({ id }) => id).sort()).toEqual(['newer', 'reply', 'root']);
		expect(snap?.linkedThreadError).toBeUndefined();
		loader.dispose();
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
			chatApi: { snapshot, subscribe: noSubscribe },
			getOrganizationId: () => 'org-1',
			getSnapshot: () => current,
			onConversationDenied,
			onSnapshot,
			onError
		});
		await expect(loader.load()).resolves.toBe('ok');
		onSnapshot.mockClear();
		const old = loader.load();
		await expect(loader.load()).resolves.toBe('failed');
		deliverStaleRefusal('stale');
		finishOld(fakeSnap('old'));
		await expect(old).resolves.toBe('superseded');
		expect(onConversationDenied).toHaveBeenCalledExactlyOnceWith('denied');
		expect(onSnapshot).not.toHaveBeenCalled();
		expect(onError).not.toHaveBeenCalled();
	});

	it('deduplicates scoped denials and filters the older in-flight response', async () => {
		const ids = ['denied', 'retained'];
		const created_at = '2026-11-25T13:00:00Z';
		const history: ChatSnapshot = {
			sample: false,
			office_running: true,
			state: {
				...emptyChat(),
				conversations: ids.map((id) => ({
					id,
					kind: 'channel',
					members: [],
					created_at
				})),
				messages: ids.map((id) => ({
					id: 'message-' + id,
					conversation_id: id,
					from: 'sender',
					kind: 'msg',
					body: id,
					created_at
				}))
			},
			listedConversationIds: ids
		};
		const pending = Promise.withResolvers<ChatSnapshot>();
		const snapshot = vi
			.fn<ChatApi['snapshot']>()
			.mockReturnValueOnce(pending.promise)
			.mockResolvedValueOnce(history);
		const listeners = new Map<string, (id: string) => void>();
		const subscribeConversationDenials: NonNullable<ChatApi['subscribeConversationDenials']> = (
			orgId,
			listener
		) => {
			listeners.set(orgId, listener);
			return () => void listeners.delete(orgId);
		};
		let orgId = 'org-1';
		const onConversationDenied = vi.fn();
		const onSnapshot = vi.fn();
		const loader = createChatSnapshotLoader({
			chatApi: { snapshot, subscribe: noSubscribe, subscribeConversationDenials },
			getOrganizationId: () => orgId,
			getSnapshot: () => history,
			onConversationDenied,
			onSnapshot,
			onError: vi.fn()
		});
		const loading = loader.load();
		listeners.get(orgId)?.('denied');
		snapshot.mock.calls[0]?.[3]?.('denied');
		expect(onConversationDenied).toHaveBeenCalledExactlyOnceWith('denied');
		expect(onSnapshot).not.toHaveBeenCalled();
		pending.resolve(history);
		await expect(loading).resolves.toBe('ok');
		expect(onSnapshot).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				listedConversationIds: ['retained'],
				state: {
					...history.state,
					conversations: history.state.conversations.slice(1),
					messages: history.state.messages.slice(1)
				}
			}),
			expect.any(String)
		);

		orgId = 'org-2';
		listeners.get('org-1')?.('old-org-denied');
		expect(onConversationDenied).toHaveBeenCalledTimes(1);
		await loader.load();
		expect([...listeners.keys()]).toEqual(['org-2']);
		expect(onSnapshot).toHaveBeenLastCalledWith(history, expect.any(String));
		loader.dispose();
		expect(listeners.size).toBe(0);
	});

	it('withdraws mounted history after a callbackless shell snapshot sees a late 404', async () => {
		const refusal = Promise.withResolvers<{ status: number; body: unknown }>();
		let selectedReads = 0;
		const ok = (result: unknown) => ({ status: 200, body: { result } });
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'selected' }, { id: 'independent' }] })
						: ok({ channels: [] }),
				submit: async (_path, body) => {
					const { conversation } = body as { conversation: string };
					if (conversation === 'selected' && ++selectedReads === 2) return refusal.promise;
					return ok({
						messages: [{ id: conversation, conversation_id: conversation }]
					});
				}
			}
		});
		let current: ChatSnapshot | undefined;
		const withdraw = vi.fn((id: string) => {
			if (current) current = removeChatConversation(current, id);
		});
		const loader = createChatSnapshotLoader({
			chatApi: api,
			getOrganizationId: () => 'org-1',
			getSnapshot: () => current,
			onConversationDenied: withdraw,
			onSnapshot: (snapshot) => (current = snapshot),
			onError: vi.fn()
		});
		await expect(loader.load()).resolves.toBe('ok');
		const shell = api.snapshot('org-1', new AbortController().signal);
		await vi.waitFor(() => expect(selectedReads).toBe(2));
		await expect(loader.load()).resolves.toBe('ok');
		expect(current?.state.messages.map(({ id }) => id)).toEqual(['selected', 'independent']);

		refusal.resolve({ status: 404, body: {} });
		// The superseded shell read restarts once; its fresh history does not re-notify the mount.
		await expect(shell).resolves.toMatchObject({
			listedConversationIds: ['selected', 'independent']
		});
		expect(withdraw).toHaveBeenCalledExactlyOnceWith('selected');
		expect(current?.state.conversations.map(({ id }) => id)).toEqual(['independent']);
		expect(current?.state.messages.map(({ id }) => id)).toEqual(['independent']);
		loader.dispose();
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
			chatApi: { snapshot, subscribe: noSubscribe },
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

	it('subscribes once, after the first applied load and from its positions, and stops on org change and dispose', async () => {
		let orgId = 'org-1';
		const positions = { org: { epoch: 2, seq: 41 } };
		const stale = Promise.withResolvers<ChatSnapshot>();
		const snapshot = vi
			.fn<ChatApi['snapshot']>()
			.mockReturnValueOnce(stale.promise)
			.mockResolvedValueOnce({ ...fakeSnap('v1'), positions })
			.mockResolvedValueOnce(fakeSnap('v2'))
			.mockRejectedValueOnce(new Error('down'));
		const stops: ReturnType<typeof vi.fn>[] = [];
		const subscribe = vi.fn<ChatApi['subscribe']>(() => {
			const stop = vi.fn();
			stops.push(stop);
			return stop;
		});
		const loader = createChatSnapshotLoader({
			chatApi: { snapshot, subscribe },
			getOrganizationId: () => orgId,
			getSnapshot: () => undefined,
			onSnapshot: vi.fn(),
			onError: vi.fn()
		});

		const superseded = loader.load();
		await loader.load();
		stale.resolve({ ...fakeSnap('old'), positions: {} });
		await superseded;
		expect(subscribe).toHaveBeenCalledExactlyOnceWith('org-1', positions, expect.any(Function));
		await loader.load();
		expect(subscribe).toHaveBeenCalledOnce();

		orgId = 'org-2';
		await loader.load();
		expect(stops[0]).toHaveBeenCalledOnce();
		expect(subscribe).toHaveBeenLastCalledWith('org-2', undefined, expect.any(Function));
		loader.dispose();
		expect(stops[1]).toHaveBeenCalledOnce();
	});

	it('re-subscribes to conversation denials across signed-in -> signed-out -> signed-in re-login', async () => {
		let generation = 1;
		let signedIn = true;
		let sessionChanged: (() => void) | undefined;
		let denySelected = false;
		const ok = (result: unknown) => ({ status: 200, body: { result } });
		const rawApi = createHttpChatApi({
			sessionGeneration: () => generation,
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'selected' }, { id: 'other' }] })
						: ok({ channels: [] }),
				submit: async (_path, body) => {
					const { conversation } = body as { conversation: string };
					if (denySelected && conversation === 'selected') return { status: 403, body: {} };
					return ok({ messages: [{ id: `m-${conversation}`, conversation_id: conversation }] });
				}
			}
		});
		// Mirror messaging/api.ts: subscribeConversationDenials returns a no-op while signed out.
		const gatedApi: Pick<ChatApi, 'snapshot' | 'subscribe' | 'subscribeConversationDenials'> = {
			snapshot: (...args) => rawApi.snapshot(...args),
			subscribe: (...args) => rawApi.subscribe(...args),
			subscribeConversationDenials: (orgId, listener) =>
				signedIn ? rawApi.subscribeConversationDenials(orgId, listener) : () => {}
		};
		let current: ChatSnapshot | undefined;
		const onConversationDenied = vi.fn((id: string) => {
			if (current) current = removeChatConversation(current, id);
		});
		const loader = createChatSnapshotLoader({
			chatApi: gatedApi,
			getOrganizationId: () => 'org-1',
			getSessionGeneration: () => generation,
			isSignedIn: () => signedIn,
			onSessionChanged: (listener) => {
				sessionChanged = listener;
				return () => {
					sessionChanged = undefined;
				};
			},
			getSnapshot: () => current,
			onConversationDenied,
			onSnapshot: (snap) => (current = snap),
			onError: vi.fn()
		});

		await expect(loader.load()).resolves.toBe('ok');
		expect(current?.state.conversations.map(({ id }) => id)).toEqual(['selected', 'other']);

		// Sign-out increments sessionGeneration and publishes signed-out state.
		signedIn = false;
		generation++;
		sessionChanged?.();

		// Signing back in keeps the same generation while flipping signedIn back to true.
		signedIn = true;
		sessionChanged?.();

		// A withdrawal discovered elsewhere in the new session must reach the open Chat immediately.
		denySelected = true;
		await rawApi.status('org-1', 'unrelated-change');
		expect(onConversationDenied).toHaveBeenCalledExactlyOnceWith('selected');
		expect(current?.state.conversations.map(({ id }) => id)).toEqual(['other']);
		loader.dispose();
	});

	it('forwards active historyTarget options, reloads if activeConversationId switches mid-flight, and keeps SWR listedConversationIds', async () => {
		const calls: Array<{
			known?: readonly string[];
			options?: { activeConversationId?: string; historyScope?: 'active' | 'all' };
		}> = [];
		const makeSnap = (id: string): ChatSnapshot => ({
			state: {
				...emptyChat(),
				conversations: [
					{
						id,
						kind: 'channel',
						name: id,
						members: ['owner'],
						access: 'open',
						archived: false,
						created_at: '2026-12-04T00:00:00Z'
					}
				]
			},
			sample: false,
			office_running: true,
			listedConversationIds: [id]
		});
		const firstRead = Promise.withResolvers<ChatSnapshot>();
		const secondRead = Promise.withResolvers<ChatSnapshot>();
		let activeConv = 'c-1';
		let current: ChatSnapshot | undefined = {
			...makeSnap('c-1'),
			listedConversationIds: ['c-1', 'c-2']
		};
		const chatApi: Pick<ChatApi, 'snapshot' | 'subscribe'> = {
			snapshot: (_orgId, _signal, _linked, _onDenied, known, options) => {
				calls.push({ known, options });
				return calls.length === 1 ? firstRead.promise : secondRead.promise;
			},
			subscribe: () => () => {}
		};

		const loader = createChatSnapshotLoader({
			chatApi,
			getOrganizationId: () => 'org-1',
			getHistoryTarget: () => ({ activeConversationId: activeConv, historyScope: 'active' }),
			getSnapshot: () => current,
			onSnapshot: (snap) => (current = snap),
			onError: vi.fn()
		});

		const loadPromise = loader.load();
		expect(calls).toEqual([
			{
				known: ['c-1', 'c-2'],
				options: { activeConversationId: 'c-1', historyScope: 'active' }
			}
		]);

		// User clicks c-2 while c-1 load is in flight -> loader immediately reloads for c-2.
		activeConv = 'c-2';
		firstRead.resolve(makeSnap('c-1'));
		await Promise.resolve();
		await Promise.resolve();
		expect(calls).toHaveLength(2);
		expect(calls[1].options).toEqual({ activeConversationId: 'c-2', historyScope: 'active' });

		secondRead.resolve(makeSnap('c-2'));
		await expect(loadPromise).resolves.toBe('ok');
		expect(current?.state.conversations.map((c) => c.id)).toEqual(['c-2']);
		loader.dispose();
	});
});
