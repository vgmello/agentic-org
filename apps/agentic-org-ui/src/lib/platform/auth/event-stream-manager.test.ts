import { describe, expect, it, vi } from 'vitest';
import { EventStreamError } from '../http/errors';
import {
	type createEventStreamClient,
	type EventStreamOpenRequest,
	type EventStreamResult,
	type Subscription
} from '../http/events';
import { createEventStreamManager } from './event-stream-manager';
import { createLazyEventStreamManager } from './session-http-helpers';
import type { SessionRecord } from './session-record';

const SCOPE = { kind: 'organization' as const, instance_id: 'inst-1', org_id: 'org-1' };
const SUBS: Subscription[] = [{ scope: SCOPE, feed: 'messaging' }];
const PROOF_1 = 'a'.repeat(64);
const PROOF_2 = 'b'.repeat(64);
const RECORD_1: SessionRecord = {
	instance_id: 'inst-1',
	account_id: 'acc-1',
	login: 'owner',
	proof: PROOF_1,
	rotated_at_ms: 100
};

function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (reason?: unknown) => void;
	const promise = new Promise<T>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}

describe('createEventStreamManager', () => {
	it('multiplexes overlapping subscribers onto one shared stream and closes it on closeAll', () => {
		const closeA = vi.fn();
		const open = vi.fn().mockReturnValue({
			closed: deferred<EventStreamResult>().promise,
			close: closeA,
			cursor: () => undefined
		});
		const manager = createEventStreamManager(
			{ open } as unknown as ReturnType<typeof createEventStreamClient>,
			{
				isSignedIn: () => true,
				isDisposed: () => false,
				authEnabled: () => true,
				currentRecord: () => RECORD_1,
				recoverRotatedProof: vi.fn()
			}
		);

		manager.subscribe(SUBS, {});
		manager.subscribe(SUBS, {});
		expect(open).toHaveBeenCalledTimes(1);

		manager.closeAll();
		expect(closeA).toHaveBeenCalledTimes(1);
	});

	it('multiplexes distinct feeds onto 1 socket, routes frames per feed, preserves earliest cursors, and shrinks cleanly', async () => {
		const calls: EventStreamOpenRequest[] = [];
		const handles: {
			close: ReturnType<typeof vi.fn>;
			closed: ReturnType<typeof deferred<EventStreamResult>>;
			cursors: Map<string, string>;
		}[] = [];
		const open = vi.fn((req: EventStreamOpenRequest) => {
			calls.push(req);
			const closed = deferred<EventStreamResult>();
			const cursors = new Map<string, string>();
			const close = vi.fn(() => closed.resolve({ reason: 'aborted', cursors: new Map(cursors) }));
			const record = (sub: { scope: unknown; feed: string; cursor?: string }) => {
				if (sub.cursor) cursors.set(`${JSON.stringify(sub.scope)}:${sub.feed}`, sub.cursor);
			};
			const origOnFrame = req.handlers?.onFrame;
			if (req.handlers && origOnFrame) {
				req.handlers.onFrame = async (frame) => {
					if (frame.type === 'ready') frame.subscriptions.forEach(record);
					else if (frame.type === 'change') record(frame);
					await origOnFrame(frame);
				};
			}
			handles.push({ close, closed, cursors });
			return {
				closed: closed.promise,
				close,
				cursor: (scope: Subscription['scope'], feed: Subscription['feed']) =>
					cursors.get(`${JSON.stringify(scope)}:${feed}`)
			};
		});

		const manager = createEventStreamManager(
			{ open } as unknown as ReturnType<typeof createEventStreamClient>,
			{
				isSignedIn: () => true,
				isDisposed: () => false,
				authEnabled: () => true,
				currentRecord: () => RECORD_1,
				recoverRotatedProof: vi.fn()
			}
		);

		const inboxChanges: string[] = [];
		const presenceChanges: string[] = [];
		const chatChanges: string[] = [];

		// 1) Inbox subscribes organization + messaging
		const stopInbox = manager.subscribe(
			[
				{ scope: SCOPE, feed: 'organization', cursor: 'org:org-1:1:10' },
				{ scope: SCOPE, feed: 'messaging', cursor: 'msg:org-1:boot-1:20' }
			],
			{
				onChange: (f) => {
					inboxChanges.push(f.feed);
				}
			}
		);
		expect(open).toHaveBeenCalledTimes(1);

		// 2) Presence adds presence feed -> closes first socket, opens 1 merged socket with 3 feeds
		const stopPresence = manager.subscribe([{ scope: SCOPE, feed: 'presence' }], {
			onChange: (f) => {
				presenceChanges.push(f.feed);
			}
		});
		expect(handles[0].close).toHaveBeenCalledTimes(1);
		expect(open).toHaveBeenCalledTimes(2);
		expect(calls[1].subscriptions).toEqual([
			{ scope: SCOPE, feed: 'organization', cursor: 'org:org-1:1:10' },
			{ scope: SCOPE, feed: 'messaging', cursor: 'msg:org-1:boot-1:20' },
			{ scope: SCOPE, feed: 'presence' }
		]);

		// 3) Chat subscribes to already-open feeds with equal/newer cursor -> ZERO extra socket reopen
		const stopChat = manager.subscribe(
			[
				{ scope: SCOPE, feed: 'organization', cursor: 'org:org-1:1:12' },
				{ scope: SCOPE, feed: 'messaging', cursor: 'msg:org-1:boot-1:22' },
				{ scope: SCOPE, feed: 'presence' }
			],
			{
				onChange: (f) => {
					chatChanges.push(f.feed);
				}
			}
		);
		expect(open).toHaveBeenCalledTimes(2);

		// Frames route strictly to matching subscribers and advance saved cursors
		await calls[1].handlers?.onFrame?.({
			type: 'change',
			scope: SCOPE,
			feed: 'messaging',
			cursor: 'msg:org-1:boot-1:25',
			event: 'messaging.changed',
			data: null
		});
		await calls[1].handlers?.onFrame?.({
			type: 'change',
			scope: SCOPE,
			feed: 'presence',
			cursor: 'pres-1',
			event: 'presence.changed',
			data: null
		});
		expect(inboxChanges).toEqual(['messaging']);
		expect(presenceChanges).toEqual(['presence']);
		expect(chatChanges).toEqual(['messaging', 'presence']);

		// 4) Unsubscribing Chat while Inbox + Presence cover all 3 feeds -> ZERO reconnect
		stopChat();
		expect(handles[1].close).not.toHaveBeenCalled();
		expect(open).toHaveBeenCalledTimes(2);

		// 5) Adding a subscriber with an EARLIER cursor rewinds that feed's cursor on reopen
		// even when the old handle's cursor() holds a newer cursor ('msg:org-1:boot-1:25')
		const stopEarly = manager.subscribe(
			[{ scope: SCOPE, feed: 'messaging', cursor: 'msg:org-1:boot-1:18' }],
			{}
		);
		expect(handles[1].close).toHaveBeenCalledTimes(1);
		expect(open).toHaveBeenCalledTimes(3);
		expect(calls[2].subscriptions.find((s) => s.feed === 'messaging')?.cursor).toBe(
			'msg:org-1:boot-1:18'
		);
		// Let old handle[1]'s close microtask settle and verify it does NOT clobber the rewound cursor.
		await Promise.resolve();
		await Promise.resolve();
		stopEarly();

		// 6) Dropping the sole presence subscriber shrinks cleanly and preserves remaining cursors
		stopPresence();
		expect(handles[2].close).toHaveBeenCalledTimes(1);
		expect(open).toHaveBeenCalledTimes(4);
		expect(calls[3].subscriptions.map((s) => s.feed)).toEqual(['organization', 'messaging']);

		// 7) Dropping the final subscriber closes the socket cleanly
		stopInbox();
		expect(handles[3].close).toHaveBeenCalledTimes(1);
		expect(open).toHaveBeenCalledTimes(4);
	});

	it('reconnects on ended from the saved cursor and adds no resync of its own', async () => {
		const first = deferred<EventStreamResult>();
		const second = deferred<EventStreamResult>();
		const calls: EventStreamOpenRequest[] = [];
		const open = vi.fn((req: EventStreamOpenRequest) => {
			calls.push(req);
			const idx = calls.length;
			return {
				closed: idx === 1 ? first.promise : second.promise,
				close: vi.fn(),
				cursor: () => (idx === 1 ? 'cur-10' : 'cur-20')
			};
		});

		const scheduled: (() => void)[] = [];
		const manager = createEventStreamManager(
			{ open } as unknown as ReturnType<typeof createEventStreamClient>,
			{
				isSignedIn: () => true,
				isDisposed: () => false,
				authEnabled: () => true,
				currentRecord: () => RECORD_1,
				recoverRotatedProof: vi.fn()
			},
			(fn) => {
				scheduled.push(fn);
				return scheduled.length as unknown as ReturnType<typeof setTimeout>;
			},
			vi.fn()
		);

		const onResync = vi.fn();
		const stop = manager.subscribe(SUBS, { onResync });

		first.resolve({ reason: 'ended', cursors: new Map() });
		await Promise.resolve();
		await Promise.resolve();
		expect(scheduled).toHaveLength(1);

		scheduled[0]();
		expect(calls).toHaveLength(2);
		expect(calls[1].subscriptions[0].cursor).toBe('cur-10');

		await calls[1].handlers?.onFrame?.({
			type: 'ready',
			subscriptions: [{ scope: SCOPE, feed: 'messaging', cursor: 'cur-10' }]
		});
		expect(onResync).not.toHaveBeenCalled();
		stop();
	});

	it('schedules a reconnect when open() throws synchronously instead of escaping', () => {
		const calls: EventStreamOpenRequest[] = [];
		const open = vi.fn((req: EventStreamOpenRequest) => {
			calls.push(req);
			if (calls.length === 1) throw new Error('not dispatched');
			return {
				closed: deferred<EventStreamResult>().promise,
				close: vi.fn(),
				cursor: () => undefined
			};
		});

		const scheduled: (() => void)[] = [];
		const manager = createEventStreamManager(
			{ open } as unknown as ReturnType<typeof createEventStreamClient>,
			{
				isSignedIn: () => true,
				isDisposed: () => false,
				authEnabled: () => true,
				currentRecord: () => RECORD_1,
				recoverRotatedProof: vi.fn()
			},
			(fn) => {
				scheduled.push(fn);
				return scheduled.length as unknown as ReturnType<typeof setTimeout>;
			},
			vi.fn()
		);

		expect(() => manager.subscribe(SUBS, {})).not.toThrow();
		expect(scheduled).toHaveLength(1);

		expect(() => scheduled[0]()).not.toThrow();
		expect(calls).toHaveLength(2);
	});

	it('recovers rotated proof on 401 and does not reconnect on session_ended', async () => {
		let current: SessionRecord = RECORD_1;
		const first = deferred<EventStreamResult>();
		const second = deferred<EventStreamResult>();
		const calls: EventStreamOpenRequest[] = [];
		const open = vi.fn((req: EventStreamOpenRequest) => {
			calls.push(req);
			return {
				closed: calls.length === 1 ? first.promise : second.promise,
				close: vi.fn(),
				cursor: () => undefined
			};
		});

		const scheduled: (() => void)[] = [];
		const manager = createEventStreamManager(
			{ open } as unknown as ReturnType<typeof createEventStreamClient>,
			{
				isSignedIn: () => true,
				isDisposed: () => false,
				authEnabled: () => true,
				currentRecord: () => current,
				recoverRotatedProof: vi.fn(async () => {
					current = { ...RECORD_1, proof: PROOF_2 };
					return PROOF_2;
				})
			},
			(fn) => {
				scheduled.push(fn);
				return scheduled.length as unknown as ReturnType<typeof setTimeout>;
			},
			vi.fn()
		);

		manager.subscribe(SUBS, {});
		first.reject(new EventStreamError(401));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(scheduled).toHaveLength(1);

		scheduled[0]();
		expect(calls).toHaveLength(2);
		expect(calls[1].proof).toBe(PROOF_2);

		second.resolve({ reason: 'session_ended', cursors: new Map() });
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(scheduled).toHaveLength(1);
	});

	it('delivers scoped ready to late subscribers, rewinds on cursorless/pre-ready joins, isolates errors, ignores stale frames, and recovers after 4xx feed unsubscribe', async () => {
		const calls: EventStreamOpenRequest[] = [];
		const closedList: ReturnType<typeof deferred<EventStreamResult>>[] = [];
		const open = vi.fn((req: EventStreamOpenRequest) => {
			calls.push(req);
			const closed = deferred<EventStreamResult>();
			closedList.push(closed);
			return {
				closed: closed.promise,
				close: vi.fn(() => closed.resolve({ reason: 'aborted', cursors: new Map() })),
				cursor: () => undefined
			};
		});
		const delays: number[] = [];
		const scheduled: (() => void)[] = [];
		const manager = createEventStreamManager(
			{ open } as unknown as ReturnType<typeof createEventStreamClient>,
			{
				isSignedIn: () => true,
				isDisposed: () => false,
				authEnabled: () => true,
				currentRecord: () => RECORD_1,
				recoverRotatedProof: vi.fn()
			},
			(fn, ms) => {
				delays.push(ms);
				scheduled.push(fn);
				return scheduled.length as unknown as ReturnType<typeof setTimeout>;
			},
			vi.fn()
		);

		// 1) Cursorless presence feed opens and receives real gateway cursors on ready + change
		const stopA = manager.subscribe([{ scope: SCOPE, feed: 'presence' }], {
			onChange: () => {
				throw new Error('subscriber A failed');
			}
		});
		await calls[0].handlers?.onFrame?.({
			type: 'ready',
			subscriptions: [{ scope: SCOPE, feed: 'presence', cursor: 'org:org-1:live' }]
		});
		await calls[0].handlers?.onFrame?.({
			type: 'change',
			scope: SCOPE,
			feed: 'presence',
			cursor: 'presence:org-1:5',
			event: 'presence.changed',
			data: null
		});

		// 2) Late cursorless subscriber joins already-ready presence feed -> ZERO socket reopen,
		// and still receives synthetic scoped ready
		const lateReady = vi.fn();
		const lateChange = vi.fn();
		const stopB = manager.subscribe([{ scope: SCOPE, feed: 'presence' }], {
			onReady: lateReady,
			onChange: lateChange
		});
		expect(open).toHaveBeenCalledTimes(1);
		await Promise.resolve();
		await Promise.resolve();
		expect(lateReady).toHaveBeenCalledOnce();

		// Subscriber A throwing does NOT block subscriber B from receiving change frames
		await calls[0].handlers?.onFrame?.({
			type: 'change',
			scope: SCOPE,
			feed: 'presence',
			cursor: 'presence:org-1:6',
			event: 'presence.changed',
			data: null
		});
		expect(lateChange).toHaveBeenCalledOnce();

		// 3) Cursor-bearing subscriber joins pre-ready cursorless org feed -> rewinds to its cursor;
		// then cursorless subscriber joins cursor-bearing org feed -> rewinds cursorless
		const stopOrg1 = manager.subscribe([{ scope: SCOPE, feed: 'organization' }], {});
		expect(open).toHaveBeenCalledTimes(2);
		const stopOrg2 = manager.subscribe(
			[{ scope: SCOPE, feed: 'organization', cursor: 'org:org-1:1:10' }],
			{}
		);
		expect(open).toHaveBeenCalledTimes(3);
		expect(calls[2].subscriptions.find((s) => s.feed === 'organization')?.cursor).toBe(
			'org:org-1:1:10'
		);
		const stopOrg3 = manager.subscribe([{ scope: SCOPE, feed: 'organization' }], {});
		expect(open).toHaveBeenCalledTimes(4);
		expect(calls[3].subscriptions.find((s) => s.feed === 'organization')?.cursor).toBeUndefined();

		// Stale frame from closed socket[0] is ignored completely
		lateChange.mockClear();
		await calls[0].handlers?.onFrame?.({
			type: 'change',
			scope: SCOPE,
			feed: 'presence',
			cursor: '',
			event: 'presence.changed',
			data: null
		});
		expect(lateChange).not.toHaveBeenCalled();

		// 4) Non-401 4xx on offending 'work' feed pauses reconnect; unsubscribing 'work' revives healthy feeds
		const stopBad = manager.subscribe([{ scope: SCOPE, feed: 'work' }], {});
		expect(open).toHaveBeenCalledTimes(5);
		closedList[4].reject(new EventStreamError(403));
		await new Promise((r) => setTimeout(r, 0));
		expect(scheduled).toHaveLength(0);
		stopBad();
		expect(open).toHaveBeenCalledTimes(6);
		expect(calls[5].subscriptions.map((s) => s.feed)).not.toContain('work');

		// 5) Exponential backoff doubles and resets on ready
		closedList[5].resolve({ reason: 'ended', cursors: new Map() });
		await new Promise((r) => setTimeout(r, 0));
		expect(delays).toEqual([1000]);
		scheduled[0]();
		closedList[6].resolve({ reason: 'ended', cursors: new Map() });
		await new Promise((r) => setTimeout(r, 0));
		expect(delays).toEqual([1000, 2000]);
		scheduled[1]();
		await calls[7].handlers?.onFrame?.({
			type: 'ready',
			subscriptions: [{ scope: SCOPE, feed: 'presence', cursor: 'org:org-1:live' }]
		});
		closedList[7].resolve({ reason: 'ended', cursors: new Map() });
		await new Promise((r) => setTimeout(r, 0));
		expect(delays).toEqual([1000, 2000, 1000]);

		stopA();
		stopB();
		stopOrg1();
		stopOrg2();
		stopOrg3();
	});

	it('createLazyEventStreamManager guards early stop() and closeAll() races before module settles', async () => {
		const auth = {
			isSignedIn: () => true,
			isDisposed: () => false,
			authEnabled: () => true,
			currentRecord: () => RECORD_1,
			recoverRotatedProof: vi.fn()
		};
		const makeClient = () => {
			const close = vi.fn();
			const open = vi.fn(() => ({
				closed: deferred<EventStreamResult>().promise,
				close,
				cursor: () => undefined
			}));
			return {
				client: { open } as unknown as ReturnType<typeof createEventStreamClient>,
				open,
				close
			};
		};

		// 1) Early stop before dynamic import resolves must never open the socket.
		const first = makeClient();
		const lazyA = createLazyEventStreamManager(first.client, auth);
		const stopEarly = lazyA.subscribe(SUBS, {});
		stopEarly();
		await new Promise((r) => setTimeout(r, 0));
		expect(first.open).not.toHaveBeenCalled();

		// 2) closeAll() before dynamic import resolves increments epoch and prevents stale open.
		const second = makeClient();
		const lazyB = createLazyEventStreamManager(second.client, auth);
		lazyB.subscribe(SUBS, {});
		lazyB.closeAll();
		await new Promise((r) => setTimeout(r, 0));
		expect(second.open).not.toHaveBeenCalled();

		// 3) Subsequent subscribe after lazy module loaded opens normally and closes on closeAll.
		lazyB.subscribe(SUBS, {});
		await new Promise((r) => setTimeout(r, 0));
		expect(second.open).toHaveBeenCalledTimes(1);
		lazyB.closeAll();
		expect(second.close).toHaveBeenCalledTimes(1);
	});
});
