import { EventStreamError, NotDispatchedError } from '../http/errors';
import { isResumeCursor, mergeFeedCursor } from '../http/event-cursor';
import type {
	createEventStreamClient,
	EventFrame,
	EventStreamHandle,
	EventStreamHandlers,
	Subscription
} from '../http/events';
import { readScope, WireDecodeError } from '../http/wire';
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

type ReadyFrame = Extract<EventFrame, { type: 'ready' }>;
type ReadySub = ReadyFrame['subscriptions'][number];
type Entry = {
	subs: readonly Subscription[];
	keys: ReadonlySet<string>;
	handlers: EventStreamHandlers;
	stopped: boolean;
};

function keyOf(scope: unknown, feed: string): string {
	if (feed === 'unknown') return '';
	try {
		return `${JSON.stringify(readScope(scope))}:${feed}`;
	} catch {
		return '';
	}
}

function recordValidatedCursor(
	cursors: Map<string, string>,
	scope: unknown,
	feed: string,
	cursor: string
): void {
	if (feed === 'unknown' || !cursor) return;
	try {
		const known = readScope(scope);
		if (isResumeCursor(known, feed, cursor)) {
			cursors.set(`${JSON.stringify(known)}:${feed}`, cursor);
		}
	} catch {
		// Ignore unsupported scopes.
	}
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

async function deliverToEntry(entry: Entry, frame: EventFrame): Promise<void> {
	if (entry.stopped) return;
	try {
		await entry.handlers.onFrame?.(frame);
		if (entry.stopped) return;
		const method = HANDLERS[frame.type];
		await (entry.handlers[method] as ((f: EventFrame) => void | Promise<void>) | undefined)?.(
			frame
		);
	} catch {
		// Isolate subscriber callback errors so one listener cannot tear down the shared socket.
	}
}

/**
 * Multiplexes all active SSE subscriptions for a session controller onto ONE shared
 * `/api/v1/events/stream` socket per tab so HTTP/1.1's 6-connection limit is never starved.
 * Preserves per-feed resume cursors (earliest across overlapping subscribers), delivers scoped
 * `ready` to late subscribers joining already-ready feeds, reconnects transient drops with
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
	const readyByKey = new Map<string, ReadySub>();
	let activeKeys = new Set<string>();
	let activeSubs: Subscription[] = [];
	let handle: EventStreamHandle | undefined;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let attempt = 0;
	let connSeq = 0;
	let terminalEnded = false;

	const clearTimer = () => {
		if (timer !== undefined) {
			cancelSchedule(timer);
			timer = undefined;
		}
	};

	const captureCursors = (
		current: EventStreamHandle | undefined,
		subs: readonly Subscription[]
	) => {
		if (!current) return;
		for (const s of subs) {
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

	const closeCurrent = (capture: boolean) => {
		const prev = handle;
		const prevSubs = activeSubs;
		if (capture) captureCursors(prev, prevSubs);
		connSeq++;
		handle = undefined;
		activeKeys = new Set();
		activeSubs = [];
		readyByKey.clear();
		prev?.close();
	};

	const resetAll = () => {
		clearTimer();
		attempt = 0;
		terminalEnded = false;
		closeCurrent(false);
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
		readyByKey.clear();

		const onFrame = async (frame: EventFrame) => {
			if (seq !== connSeq) return;
			if (frame.type === 'ready') {
				attempt = 0;
				for (const s of frame.subscriptions) {
					const k = keyOf(s.scope, s.feed);
					if (k) readyByKey.set(k, s);
					recordValidatedCursor(cursors, s.scope, s.feed, s.cursor);
				}
			} else if (frame.type === 'change') {
				recordValidatedCursor(cursors, frame.scope, frame.feed, frame.cursor);
			}
			for (const entry of [...subscribers]) {
				if (seq !== connSeq) return;
				if (entry.stopped) continue;
				const delivered = routeFrame(entry, frame);
				if (delivered) await deliverToEntry(entry, delivered);
			}
		};

		try {
			const next = eventStream.open({
				subscriptions: list,
				...(expected ? { proof: expected.proof } : { authless: true }),
				handlers: { onFrame }
			});
			handle = next;
			void next.closed
				.then((result) => {
					if (seq !== connSeq) return;
					captureCursors(next, list);
					if (handle === next) handle = undefined;
					readyByKey.clear();
					if (result.reason === 'session_ended') {
						terminalEnded = true;
						return;
					}
					if (!subscribers.size || result.reason === 'aborted') {
						return;
					}
					queueReconnect(false);
				})
				.catch((error: unknown) => {
					if (seq !== connSeq) return;
					captureCursors(next, list);
					if (handle === next) handle = undefined;
					readyByKey.clear();
					void handleFailure(error, expected, seq);
				});
		} catch {
			handle = undefined;
			activeKeys = new Set();
			activeSubs = [];
			readyByKey.clear();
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

		terminalEnded = false;
		// Capture live handle cursors BEFORE merging/rewinding so closeCurrent never clobbers a rewind.
		if (handle) captureCursors(handle, activeSubs);

		const keys = new Set<string>();
		let needsReopen = !handle;
		const hadOpenHandle = Boolean(handle);
		for (const s of subscriptions) {
			const k = keyOf(s.scope, s.feed);
			if (!k) continue;
			keys.add(k);
			const feedOpen = hadOpenHandle && activeKeys.has(k);
			if (!feedOpen) needsReopen = true;
			const merged = mergeFeedCursor(s.scope, s.feed, cursors.get(k), s.cursor, feedOpen);
			if (merged.cursor !== undefined) cursors.set(k, merged.cursor);
			else if (merged.rewind) cursors.delete(k);
			if (merged.rewind) needsReopen = true;
		}
		const entry: Entry = { subs: [...subscriptions], keys, handlers, stopped: false };
		subscribers.add(entry);

		if (needsReopen) {
			if (timer === undefined) {
				if (handle) closeCurrent(false);
				connect();
			}
		} else if (entry.handlers.onReady || entry.handlers.onFrame) {
			const matchingReady: ReadySub[] = [];
			for (const k of entry.keys) {
				const readySub = readyByKey.get(k);
				if (readySub) matchingReady.push(readySub);
			}
			if (matchingReady.length === entry.keys.size && matchingReady.length > 0) {
				const seq = connSeq;
				queueMicrotask(() => {
					if (entry.stopped || seq !== connSeq || auth.isDisposed() || !auth.isSignedIn()) return;
					void deliverToEntry(entry, { type: 'ready', subscriptions: matchingReady });
				});
			}
		}

		return () => {
			if (entry.stopped) return;
			entry.stopped = true;
			subscribers.delete(entry);
			if (!subscribers.size) return resetAll();
			const [, remaining] = mergedSubs();
			const dropped = [...activeKeys].filter((k) => !remaining.has(k));
			if (dropped.length) {
				if (handle) closeCurrent(true);
				for (const k of dropped) {
					cursors.delete(k);
					readyByKey.delete(k);
				}
				if (!terminalEnded && timer === undefined) connect();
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
