import { describe, expect, it } from 'vitest';
import type { ActivityQuery, ActivityRow } from '$lib/modules/activity/types';
import { FeedChannel, LiveStart, ReadGeneration } from './activity-feed-channel.svelte';

function makeRow(id: string, at: string, kind: ActivityRow['kind'] = 'work'): ActivityRow {
	return {
		id,
		at,
		actor: { id: 'mem-1', name: 'Noor', kind: 'agent' },
		kind,
		action: 'message',
		text: `Event ${id}`,
		teamIds: [],
		projectIds: [],
		memberIds: []
	};
}

const allQuery: ActivityQuery = { kind: 'all' };

describe('FeedChannel state machine', () => {
	it('replaces rows the server no longer lists and carries only windowed sources', () => {
		const channel = new FeedChannel(new LiveStart());
		const { seq } = channel.beginFetch(true);
		expect(seq).toBe(1);
		expect(channel.phase).toBe('loading');
		expect(channel.inFlight).toBe(true);

		const olderChat = makeRow('chat:m1', '2026-11-27T08:00:00Z', 'conversation');
		const listedChat = makeRow('chat:m2', '2026-11-27T08:04:00Z', 'conversation');
		const mailbox: ActivityRow = {
			...makeRow('inbox:hq:msg:m3', '2026-11-27T07:59:00Z', 'conversation'),
			openMailbox: { reference: 'hq:msg:m3' }
		};
		channel.applySuccess('org-1', allQuery, {
			rows: [
				makeRow('work:T1:1', '2026-11-27T08:01:00Z'),
				makeRow('inbox:Q1', '2026-11-27T08:02:00Z', 'conversation'),
				listedChat,
				olderChat,
				mailbox
			],
			more: 0
		});
		channel.beginFetch(false);

		channel.catchupFailedOrg = 'org-1';
		const updatedWork = makeRow('work:T1:2', '2026-11-27T08:03:00Z');
		const cleared = channel.applySuccess('org-1', allQuery, {
			rows: [listedChat, updatedWork],
			more: 0
		});
		expect(cleared).toBe(true);
		expect(channel.phase).toBe('ready');
		expect(channel.inFlight).toBe(false);
		expect(channel.rows).toEqual([listedChat, updatedWork, olderChat, mailbox]);
		expect(channel.more).toBe(0);
	});

	it('drops a carried row whose snoozed message is listed again and caps the merged page', () => {
		const channel = new FeedChannel(new LiveStart());
		channel.beginFetch(true);
		const snoozed = (id: string, at: string): ActivityRow => ({
			...makeRow(id, at, 'conversation'),
			snoozedChatMessageId: 'msg-1'
		});
		channel.applySuccess('org-1', allQuery, {
			rows: [
				makeRow('chat:old', '2026-11-27T08:00:00Z', 'conversation'),
				snoozed('inbox:chat:msg:old', '2026-11-27T08:01:00Z')
			],
			more: 0
		});
		const start = Date.parse('2026-11-27T09:00:00Z');
		const page = Array.from({ length: 199 }, (_, i) =>
			makeRow(`work:new-${i}:1`, new Date(start + i * 1000).toISOString())
		);
		channel.beginFetch(false);
		channel.applySuccess('org-1', allQuery, {
			rows: [...page, snoozed('inbox:chat:msg:new', '2026-11-27T08:59:00Z')],
			more: 0
		});
		expect(channel.rows).toHaveLength(200);
		expect(channel.rows?.[0].id).toBe('work:new-198:1');
		expect(channel.rows?.some(({ id }) => id === 'chat:old' || id === 'inbox:chat:msg:old')).toBe(
			false
		);
		expect(channel.more).toBe(1);
	});

	it('records hard failures and resets cleanly', () => {
		const channel = new FeedChannel(new LiveStart());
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
		const channel = new FeedChannel(new LiveStart());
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

describe('LiveStart', () => {
	const at = (seq: number) => ({ org: { epoch: 1, seq } });

	it('starts from the first load, keeps its start for later loads and lowers it for an earlier one', () => {
		const start = new LiveStart();
		start.offer('org-1', at(5));
		const first = start.current;
		expect(first).toEqual({ organizationId: 'org-1', positions: at(5) });
		start.offer('org-1', at(9));
		expect(start.current).toBe(first);
		start.offer('org-1', at(3));
		expect(start.current).toEqual({ organizationId: 'org-1', positions: at(3) });
		start.offer('org-2', at(7));
		expect(start.current).toEqual({ organizationId: 'org-2', positions: at(7) });
	});

	it('goes cursorless after a failure only when nothing is held, and a start missing a feed never moves', () => {
		const start = new LiveStart();
		start.offer('org-1');
		const cursorless = start.current;
		expect(cursorless).toEqual({ organizationId: 'org-1', positions: {} });
		start.offer('org-1', at(2));
		start.offer('org-1', at(1));
		expect(start.current).toBe(cursorless);

		const held = new LiveStart();
		held.offer('org-1', at(4));
		const kept = held.current;
		held.offer('org-1');
		expect(held.current).toBe(kept);
	});
});
