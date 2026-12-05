import type { ActivityQuery, ActivityRow } from '$lib/modules/activity/types';
import { earliestPositions, type FeedPositions } from '$lib/platform/http/event-cursor';
import type { FeedPhase } from './assembly-model';
import { mergeFeedPage } from './assembly-stream';

export const ACTIVITY_FEED_LIMIT = 200;

/** One numbered read at a time. Starting the next read or cancelling aborts the one in flight. */
export class ReadGeneration {
	#seq = 0;
	#controller: AbortController | undefined;

	get seq(): number {
		return this.#seq;
	}

	/** Supersedes the current read; its signal goes all the way to the HTTP transport. */
	next(): { seq: number; signal: AbortSignal } {
		this.cancel();
		this.#controller = new AbortController();
		return { seq: this.#seq, signal: this.#controller.signal };
	}

	/** Makes the current read stale and aborts its request. */
	cancel(): void {
		this.#seq += 1;
		this.#controller?.abort();
		this.#controller = undefined;
	}
}

/**
 * Where a live subscription starts: the earliest positions of the organization's applied loads, so it replays
 * everything any of them may have missed. A feed missing from any load stays missing (the web resyncs it once); an
 * offer that is not earlier keeps the same object, so an effect reading `current` does not re-run.
 */
export class LiveStart {
	current = $state.raw<{ organizationId: string; positions: FeedPositions }>();

	/** A settled load's positions, or nothing after a failed load (cursorless when nothing is held yet, then kept). */
	offer(organizationId: string, positions?: FeedPositions): void {
		const held =
			this.current?.organizationId === organizationId ? this.current.positions : undefined;
		if (!held) this.current = { organizationId, positions: positions ?? {} };
		else if (positions && earliestPositions(held, positions) !== held)
			this.current = { organizationId, positions: earliestPositions(held, positions) };
	}
}

export class FeedChannel {
	rows = $state.raw<ActivityRow[] | undefined>(undefined);
	phase = $state<FeedPhase>('loading');
	error = $state<string | undefined>(undefined);
	more = $state(0);
	retrySeq = $state(0);
	catchupFailedOrg = $state<string | undefined>(undefined);

	inFlight = false;
	pendingReconcile = false;
	reconnectPendingFetch = false;
	readonly #reads = new ReadGeneration();

	constructor(private readonly start: LiveStart) {}

	get seq(): number {
		return this.#reads.seq;
	}

	reset(): void {
		this.#reads.cancel();
		this.inFlight = false;
		this.pendingReconcile = false;
	}

	filterRows(keep: (row: ActivityRow) => boolean): void {
		this.rows = this.rows?.filter(keep);
	}

	beginFetch(showLoading: boolean): { seq: number; signal: AbortSignal } {
		const read = this.#reads.next();
		this.inFlight = true;
		if (showLoading) {
			this.pendingReconcile = false;
			this.phase = 'loading';
			this.error = undefined;
			this.more = 0;
			this.rows = undefined;
		}
		return read;
	}

	applySuccess(
		id: string,
		query: ActivityQuery,
		res: { rows: ActivityRow[]; more: number; positions?: FeedPositions }
	): boolean {
		this.start.offer(id, res.positions ?? {});
		const merged = mergeFeedPage(this.rows, res, query, ACTIVITY_FEED_LIMIT);
		this.rows = merged.rows;
		this.more = merged.more;
		this.phase = 'ready';
		this.error = undefined;
		const clearedCatchup = this.catchupFailedOrg === id;
		if (clearedCatchup) this.catchupFailedOrg = undefined;
		this.inFlight = false;
		return clearedCatchup;
	}

	applyHardFailure(id: string, showLoading: boolean, err: unknown, fallbackMessage: string): void {
		this.start.offer(id);
		this.pendingReconcile = false;
		this.inFlight = false;
		this.rows = undefined;
		this.more = 0;
		this.phase = 'error';
		this.error = err instanceof Error && err.message ? err.message : fallbackMessage;
		if (!showLoading) this.catchupFailedOrg = id;
	}

	queueReconnectFetch(trigger: () => void): void {
		this.reconnectPendingFetch = true;
		if (this.inFlight) this.pendingReconcile = true;
		else trigger();
	}

	reconcileOnSubscribe(trackingReconnect: boolean, trigger: () => void): void {
		if (this.inFlight) {
			if (trackingReconnect) this.reconnectPendingFetch = true;
			this.pendingReconcile = true;
		} else if (this.phase === 'ready' || this.phase === 'error') {
			if (trackingReconnect) this.reconnectPendingFetch = true;
			trigger();
		}
	}

	/** Handles a channel fetch failure; returns true when caller should finish reconnect bookkeeping. */
	handleFailure(
		id: string,
		showLoading: boolean,
		err: unknown,
		isActive: () => boolean,
		catchUp: () => void,
		fallbackMessage: string
	): boolean {
		if (!showLoading && this.phase === 'ready') {
			this.inFlight = false;
			if (this.pendingReconcile && isActive()) {
				this.pendingReconcile = false;
				catchUp();
				return false;
			}
			this.pendingReconcile = false;
			this.catchupFailedOrg = id;
			this.reconnectPendingFetch = false;
			return true;
		}
		if (this.pendingReconcile && isActive()) {
			this.pendingReconcile = false;
			catchUp();
			return false;
		}
		this.applyHardFailure(id, showLoading, err, fallbackMessage);
		this.reconnectPendingFetch = false;
		return true;
	}
}
