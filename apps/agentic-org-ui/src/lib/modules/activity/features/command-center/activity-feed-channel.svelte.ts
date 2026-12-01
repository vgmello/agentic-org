import { SvelteSet } from 'svelte/reactivity';
import type { ActivityQuery, ActivityRow } from '$lib/modules/activity/types';
import { mergeLiveActivityRows, type FeedPhase } from './assembly-model';

export const ACTIVITY_FEED_LIMIT = 200;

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
	seq = 0;

	reset(): void {
		this.seq += 1;
		this.inFlight = false;
		this.pendingReconcile = false;
	}

	filterRows(keep: (row: ActivityRow) => boolean): void {
		this.rows = this.rows?.filter(keep);
	}

	beginFetch(showLoading: boolean): number {
		const nextSeq = ++this.seq;
		this.inFlight = true;
		if (showLoading) {
			this.pendingReconcile = false;
			this.phase = 'loading';
			this.error = undefined;
			this.more = 0;
			this.rows = undefined;
		}
		return nextSeq;
	}

	applySuccess(
		id: string,
		query: ActivityQuery,
		res: { rows: ActivityRow[]; more: number }
	): boolean {
		const ids = new SvelteSet(res.rows.map(({ id }) => id));
		const snoozedIds = new SvelteSet(res.rows.map((row) => row.snoozedChatMessageId));
		const carried =
			this.rows?.filter(
				(row) =>
					!ids.has(row.id) &&
					(!row.snoozedChatMessageId || !snoozedIds.has(row.snoozedChatMessageId))
			) ?? [];
		const merged = mergeLiveActivityRows(res.rows, carried, query, ACTIVITY_FEED_LIMIT, 0);
		this.rows = merged.rows;
		this.more = Math.max(res.more, merged.more);
		this.phase = 'ready';
		this.error = undefined;
		const clearedCatchup = this.catchupFailedOrg === id;
		if (clearedCatchup) this.catchupFailedOrg = undefined;
		this.inFlight = false;
		return clearedCatchup;
	}

	applyHardFailure(id: string, showLoading: boolean, err: unknown, fallbackMessage: string): void {
		this.pendingReconcile = false;
		this.inFlight = false;
		this.rows = undefined;
		this.more = 0;
		this.phase = 'error';
		this.error = err instanceof Error && err.message ? err.message : fallbackMessage;
		if (!showLoading) this.catchupFailedOrg = id;
	}
}
