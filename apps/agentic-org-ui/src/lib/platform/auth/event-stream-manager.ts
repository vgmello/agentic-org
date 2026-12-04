import { EventStreamError, NotDispatchedError } from '../http/errors';
import type {
	createEventStreamClient,
	EventFrame,
	EventStreamHandle,
	EventStreamHandlers,
	Feed,
	Subscription
} from '../http/events';
import { WireDecodeError, type Scope } from '../http/wire';
import type { SessionRecord } from './session-record';

const INITIAL_BACKOFF_MS = 1_000;
const MAX_BACKOFF_MS = 30_000;
const HANDLERS = {
	ready: 'onReady',
	change: 'onChange',
	heartbeat: 'onHeartbeat',
	resync: 'onResync',
	unavailable: 'onUnavailable',
	session_ended: 'onSessionEnded',
	unsupported: 'onUnsupported'
} as const;

export interface EventStreamAuthContext {
	isSignedIn: () => boolean;
	isDisposed: () => boolean;
	authEnabled: () => boolean;
	currentRecord: () => SessionRecord | undefined;
	recoverRotatedProof: (
		expected: SessionRecord,
		sessionReason?: 'session_ended' | 'unknown'
	) => Promise<string | undefined>;
}

type ScopeLike = { kind?: string; instance_id?: string; org_id?: string; office_id?: string };
type Entry = {
	subs: readonly Subscription[];
	keys: ReadonlySet<string>;
	handlers: EventStreamHandlers;
	stopped: boolean;
};

const keyOf = (s: ScopeLike, feed: string): string =>
	feed !== 'unknown' && s.kind && s.instance_id
		? `${s.kind}:${s.instance_id}:${s.org_id ?? ''}:${s.office_id ?? ''}:${feed}`
		: '';

function pickCursor(
	scope: Scope,
	feed: Feed,
	held: string | undefined,
	offered: string | undefined
): [string | undefined, boolean] {
	if (!offered || held === offered) return [held, false];
	if (!held) return [offered, false];
	if (scope.kind === 'organization' && (feed === 'organization' || feed === 'messaging')) {
		const pre = `${feed === 'organization' ? 'org' : 'msg'}:${scope.org_id}:`;
		const a = held.startsWith(pre) ? held.slice(pre.length).split(':') : [];
		const b = offered.startsWith(pre) ? offered.slice(pre.length).split(':') : [];
		const a1 = Number(a[1]);
		const b1 = Number(b[1]);
		if (
			a.length !== 2 ||
			b.length !== 2 ||
			!a[0] ||
			!b[0] ||
			!Number.isSafeInteger(a1) ||
			!Number.isSafeInteger(b1) ||
			(feed === 'messaging' && a[0] !== b[0])
		) {
			return [undefined, true];
		}
		const a0 = feed === 'organization' ? Number(a[0]) : 0;
		const b0 = feed === 'organization' ? Number(b[0]) : 0;
		if (!Number.isSafeInteger(a0) || !Number.isSafeInteger(b0)) return [undefined, true];
		if (b0 < a0 || (b0 === a0 && b1 < a1)) return [offered, true];
	}
	return [held, false];
}

function routeFrame(entry: Entry, frame: EventFrame): EventFrame | undefined {
	if (frame.type === 'ready') {
		const subscriptions = frame.subscriptions.filter((s) => entry.keys.has(keyOf(s.scope, s.feed)));
		return subscriptions.length ? { ...frame, subscriptions } : undefined;
	}
	if (frame.type === 'change' || frame.type === 'resync' || frame.type === 'unavailable') {
		return entry.keys.has(keyOf(frame.scope, frame.feed)) ? frame : undefined;
	}
	return frame;
}

/**
 * Multiplexes all active SSE subscriptions for a session controller onto ONE shared
 * `/api/v1/events/stream` socket per tab so HTTP/1.1's 6-connection limit is never starved.
 * Preserves per-feed resume cursors (earliest across overlapping subscribers), reconnects with
 * backoff, and aborts cleanly on sign-out, session end, or dispose.
 */
export function createEventStreamManager(
	eventStream: ReturnType<typeof createEventStreamClient> | undefined,
	auth: EventStreamAuthContext,
	schedule: (fn: () => void, ms: number) => ReturnType<typeof setTimeout> = setTimeout,
	cancelSchedule: (id: ReturnType<typeof setTimeout>) => void = clearTimeout
) {
	const subscribers = new Set<Entry>();
	const cursors = new Map<string, string>();
	let activeKeys = new Set<string>();
	let activeSubs: Subscription[] = [];
	let handle: EventStreamHandle | undefined;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let attempt = 0;
	let connSeq = 0;

	const clearTimer = () => {
		if (timer !== undefined) {
			cancelSchedule(timer);
			timer = undefined;
		}
	};

	const captureCursors = (current: EventStreamHandle | undefined) => {
		if (!current) return;
		for (const s of activeSubs) {
			const next = current.cursor(s.scope, s.feed);
			const k = next ? keyOf(s.scope, s.feed) : '';
			if (k && next) cursors.set(k, next);
		}
	};

	const mergedSubs = (): [Subscription[], Set<string>] => {
		const byKey = new Map<string, Subscription>();
		for (const entry of subscribers) {
			if (entry.stopped) continue;
			for (const s of entry.subs) {
				const k = keyOf(s.scope, s.feed);
				if (!k || byKey.has(k)) continue;
				const cursor = cursors.get(k);
				byKey.set(
					k,
					cursor !== undefined
						? { scope: s.scope, feed: s.feed, cursor }
						: { scope: s.scope, feed: s.feed }
				);
			}
		}
		return [[...byKey.values()], new Set(byKey.keys())];
	};

	const closeCurrent = () => {
		const prev = handle;
		captureCursors(prev);
		connSeq++;
		handle = undefined;
		activeKeys = new Set();
		activeSubs = [];
		prev?.close();
	};

	const resetAll = () => {
		clearTimer();
		attempt = 0;
		closeCurrent();
		cursors.clear();
	};

	const queueReconnect = (immediate = false) => {
		if (!subscribers.size || auth.isDisposed() || !auth.isSignedIn()) return;
		clearTimer();
		const delay = immediate
			? 0
			: Math.min(INITIAL_BACKOFF_MS * 2 ** Math.min(attempt, 5), MAX_BACKOFF_MS);
		attempt++;
		timer = schedule(() => {
			timer = undefined;
			connect();
		}, delay);
	};

	const handleFailure = async (
		error: unknown,
		expected: SessionRecord | undefined,
		seq: number
	) => {
		if (seq !== connSeq || !subscribers.size || auth.isDisposed() || !auth.isSignedIn()) return;
		if (error instanceof WireDecodeError || error instanceof NotDispatchedError) return;
		if (error instanceof EventStreamError && error.status === 401) {
			if (!expected) return;
			const rotated = await auth.recoverRotatedProof(expected, error.gatewayError?.session_reason);
			if (seq === connSeq && rotated) queueReconnect(true);
			return;
		}
		if (error instanceof EventStreamError && error.status >= 400 && error.status < 500) return;
		queueReconnect(false);
	};

	const onFrame = async (frame: EventFrame) => {
		if (frame.type === 'ready') {
			attempt = 0;
			for (const s of frame.subscriptions) {
				const k = s.cursor ? keyOf(s.scope, s.feed) : '';
				if (k) cursors.set(k, s.cursor);
			}
		} else if (frame.type === 'change') {
			const k = frame.cursor ? keyOf(frame.scope, frame.feed) : '';
			if (k) cursors.set(k, frame.cursor);
		}
		const method = HANDLERS[frame.type];
		for (const entry of [...subscribers]) {
			if (entry.stopped) continue;
			const delivered = routeFrame(entry, frame);
			if (!delivered) continue;
			try {
				await entry.handlers.onFrame?.(delivered);
				await (entry.handlers[method] as ((f: EventFrame) => void | Promise<void>) | undefined)?.(
					delivered
				);
			} catch {
				// Isolate subscriber callback errors so one listener cannot tear down the shared socket.
			}
		}
	};

	const connect = () => {
		if (!eventStream || !subscribers.size || auth.isDisposed() || !auth.isSignedIn()) return;
		const expected = auth.currentRecord();
		if (!expected && auth.authEnabled()) return;
		clearTimer();
		const [list, keys] = mergedSubs();
		if (!list.length) return;
		const seq = ++connSeq;
		activeSubs = list;
		activeKeys = keys;
		try {
			const next = eventStream.open({
				subscriptions: list,
				...(expected ? { proof: expected.proof } : { authless: true }),
				handlers: { onFrame }
			});
			handle = next;
			void next.closed
				.then((result) => {
					captureCursors(next);
					if (handle === next) handle = undefined;
					if (
						seq !== connSeq ||
						!subscribers.size ||
						result.reason === 'session_ended' ||
						result.reason === 'aborted'
					) {
						return;
					}
					queueReconnect(false);
				})
				.catch((error: unknown) => {
					captureCursors(next);
					if (handle === next) handle = undefined;
					void handleFailure(error, expected, seq);
				});
		} catch {
			handle = undefined;
			activeKeys = new Set();
			activeSubs = [];
			queueReconnect(false);
		}
	};

	function subscribe(
		subscriptions: readonly Subscription[],
		handlers: EventStreamHandlers
	): () => void {
		if (!eventStream || auth.isDisposed() || !auth.isSignedIn() || !subscriptions.length) {
			return () => {};
		}
		if (!auth.currentRecord() && auth.authEnabled()) return () => {};

		const keys = new Set<string>();
		let needsReopen = !handle;
		for (const s of subscriptions) {
			const k = keyOf(s.scope, s.feed);
			if (!k) continue;
			keys.add(k);
			if (!activeKeys.has(k)) needsReopen = true;
			const [cursor, rewind] = pickCursor(
				s.scope,
				s.feed,
				handle?.cursor(s.scope, s.feed) ?? cursors.get(k),
				s.cursor
			);
			if (cursor !== undefined) cursors.set(k, cursor);
			else if (rewind) cursors.delete(k);
			if (rewind) needsReopen = true;
		}
		const entry: Entry = { subs: [...subscriptions], keys, handlers, stopped: false };
		subscribers.add(entry);
		if (needsReopen && timer === undefined) {
			if (handle) closeCurrent();
			connect();
		}

		return () => {
			if (entry.stopped) return;
			entry.stopped = true;
			subscribers.delete(entry);
			if (!subscribers.size) return resetAll();
			const [, remaining] = mergedSubs();
			const dropped = [...activeKeys].filter((k) => !remaining.has(k));
			if (dropped.length && handle) {
				closeCurrent();
				for (const k of dropped) cursors.delete(k);
				connect();
			} else {
				for (const k of dropped) cursors.delete(k);
			}
		};
	}

	return Object.freeze({
		subscribe,
		closeAll() {
			for (const entry of subscribers) entry.stopped = true;
			subscribers.clear();
			resetAll();
		}
	});
}
