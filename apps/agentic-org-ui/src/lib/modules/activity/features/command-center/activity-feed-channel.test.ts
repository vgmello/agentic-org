import { describe, expect, it } from 'vitest';
import type { ActivityQuery, ActivityRow } from '$lib/modules/activity/types';
import { FeedChannel, ReadGeneration } from './activity-feed-channel.svelte';

function makeRow(id: string, at: string): ActivityRow {
	return {
		id,
		organizationId: 'org-1',
		at,
		kind: 'task.created',
		category: 'work',
		actorId: 'mem-1',
		actorName: 'Noor',
		actorKind: 'agent',
		summary: `Event ${id}`
	} as unknown as ActivityRow;
}

const emptyQuery = { kind: 'all' } as unknown as ActivityQuery;

describe('FeedChannel state machine', () => {
	it('keeps rows outside the rolling page during live reconciliation', () => {
		const channel = new FeedChannel();
		const { seq } = channel.beginFetch(true);
		expect(seq).toBe(1);
		expect(channel.phase).toBe('loading');
		expect(channel.inFlight).toBe(true);

		channel.applySuccess('org-1', emptyQuery, {
			rows: [makeRow('evt-2', '2026-11-27T08:02:00Z')],
			more: 0
		});
		channel.beginFetch(false);

		channel.catchupFailedOrg = 'org-1';
		const cleared = channel.applySuccess('org-1', emptyQuery, {
			rows: [makeRow('evt-1', '2026-11-27T08:01:00Z')],
			more: 0
		});
		expect(cleared).toBe(true);
		expect(channel.phase).toBe('ready');
		expect(channel.inFlight).toBe(false);
		expect(channel.rows?.map((r) => r.id)).toContain('evt-1');
		expect(channel.rows?.map((r) => r.id)).toContain('evt-2');
	});

	it('records hard failures and resets cleanly', () => {
		const channel = new FeedChannel();
		channel.beginFetch(false);
		channel.applyHardFailure('org-1', false, new Error('Offline'), 'Fallback');
		expect(channel.phase).toBe('error');
		expect(channel.error).toBe('Offline');
		expect(channel.catchupFailedOrg).toBe('org-1');

		channel.reset();
		expect(channel.inFlight).toBe(false);
	});
});

describe('Activity read cancellation', () => {
	it('numbers reads and aborts only the read it supersedes or cancels', () => {
		const reads = new ReadGeneration();
		const first = reads.next();
		const second = reads.next();
		expect(first.signal.aborted).toBe(true);
		expect(second.signal.aborted).toBe(false);
		expect([first.seq, second.seq, reads.seq]).toEqual([1, 2, 2]);

		reads.cancel();
		expect(second.signal.aborted).toBe(true);
		expect(reads.seq).toBe(3);
	});

	it('aborts the superseded channel read and the current one on reset', () => {
		const channel = new FeedChannel();
		const first = channel.beginFetch(true);
		const second = channel.beginFetch(false);
		expect(first.signal.aborted).toBe(true);
		expect(second.signal.aborted).toBe(false);
		expect(channel.seq).toBe(second.seq);

		channel.reset();
		expect(second.signal.aborted).toBe(true);
		expect(channel.seq).not.toBe(second.seq);
		expect(channel.inFlight).toBe(false);
	});
});
