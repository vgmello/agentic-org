import { describe, expect, it } from 'vitest';
import {
	earliestPositions,
	isResumeCursor,
	mergeFeedCursor,
	messagingFeedCursor,
	messagingFeedPosition,
	organizationFeedCursor,
	organizationFeedPosition,
	readFeedPositions,
	resumeFeeds
} from './event-cursor';

describe('organization feed cursor', () => {
	it('encodes a position in the gateway layout and reads it back', () => {
		const cursor = organizationFeedCursor('org-1', { epoch: 3, seq: 41 });
		expect(cursor).toBe('org:org-1:3:41');
		expect(organizationFeedPosition('org-1', cursor)).toEqual({ epoch: 3, seq: 41 });
		expect(
			organizationFeedPosition('org-1', organizationFeedCursor('org-1', { epoch: 0, seq: 0 }))
		).toEqual({ epoch: 0, seq: 0 });
		const largest = { epoch: Number.MAX_SAFE_INTEGER, seq: Number.MAX_SAFE_INTEGER };
		expect(organizationFeedPosition('org-1', organizationFeedCursor('org-1', largest))).toEqual(
			largest
		);
	});

	it("never reads another organization's cursor as this organization's position", () => {
		expect(organizationFeedPosition('org-1', 'org:org-2:3:41')).toBeUndefined();
		expect(organizationFeedPosition('org-1', 'org:org-10:3:41')).toBeUndefined();
		expect(organizationFeedPosition('org-10', 'org:org-1:3:41')).toBeUndefined();
		expect(organizationFeedPosition('org-1', 'org:org-1:live')).toBeUndefined();
		expect(organizationFeedPosition('org-1', 'msg:org-1:3:41')).toBeUndefined();
		expect(organizationFeedPosition('org-1', 'org:org-1:other:3:41')).toBeUndefined();
	});

	it('rejects malformed positions rather than guessing', () => {
		for (const tail of [
			'',
			'3',
			'3:',
			':41',
			'3:41:5',
			'-3:41',
			'3:-41',
			'3.5:41',
			'3:4e1',
			' 3:41',
			'3:41 ',
			'3:41\n',
			'0x3:41',
			'３:41'
		]) {
			expect(organizationFeedPosition('org-1', `org:org-1:${tail}`), tail).toBeUndefined();
		}
	});

	it('rejects positions beyond the safe integer range', () => {
		const unsafe = String(Number.MAX_SAFE_INTEGER + 1);
		expect(organizationFeedPosition('org-1', `org:org-1:${unsafe}:1`)).toBeUndefined();
		expect(organizationFeedPosition('org-1', `org:org-1:1:${unsafe}`)).toBeUndefined();
		expect(organizationFeedPosition('org-1', `org:org-1:1:${'9'.repeat(400)}`)).toBeUndefined();
	});
});

const org = { kind: 'organization', instance_id: 'i-1', org_id: 'org-1' } as const;

describe('messaging feed cursor', () => {
	it('round-trips and refuses foreign or malformed cursors', () => {
		const cursor = messagingFeedCursor('org-1', { incarnation: 'boot-7', seq: 9 });
		expect(cursor).toBe('msg:org-1:boot-7:9');
		expect(messagingFeedPosition('org-1', cursor)).toEqual({ incarnation: 'boot-7', seq: 9 });
		expect(messagingFeedPosition('org-2', cursor)).toBeUndefined();
		expect(messagingFeedPosition('org-1', 'msg:org-1::9')).toBeUndefined();
	});
});

describe('readFeedPositions', () => {
	it('reads valid positions and drops invalid ones', () => {
		expect(
			readFeedPositions({
				org_position: { epoch: 2, seq: 41 },
				messaging_position: { incarnation: 'boot-7', seq: 9 }
			})
		).toEqual({ org: { epoch: 2, seq: 41 }, messaging: { incarnation: 'boot-7', seq: 9 } });
		expect(readFeedPositions({ messaging_position: { incarnation: '', seq: 9 } })).toEqual({});
		expect(
			readFeedPositions({
				org_position: { epoch: 2, seq: 2 ** 53 },
				messaging_position: { incarnation: 'a:b', seq: 1 }
			})
		).toEqual({});
		expect(readFeedPositions(null)).toEqual({});
	});
});

describe('earliestPositions', () => {
	const held = { org: { epoch: 2, seq: 5 }, messaging: { incarnation: 'b', seq: 5 } };
	it('keeps the held start by identity when the offer is not earlier', () => {
		expect(
			earliestPositions(held, {
				org: { epoch: 2, seq: 6 },
				messaging: { incarnation: 'b', seq: 7 }
			})
		).toBe(held);
		const missing = {};
		expect(earliestPositions(missing, held)).toBe(missing);
	});
	it('lowers to an earlier offer and drops a feed from another incarnation', () => {
		expect(
			earliestPositions(held, {
				org: { epoch: 1, seq: 99 },
				messaging: { incarnation: 'c', seq: 1 }
			})
		).toEqual({ org: { epoch: 1, seq: 99 } });
	});
});

describe('resumeFeeds and isResumeCursor', () => {
	it('puts cursors only on the organization and messaging subscriptions', () => {
		expect(resumeFeeds(org, { org: { epoch: 2, seq: 41 } })).toEqual([
			{ scope: org, feed: 'organization', cursor: 'org:org-1:2:41' },
			{ scope: org, feed: 'messaging' }
		]);
	});
	it('accepts only resumable organization and messaging cursors', () => {
		expect(isResumeCursor(org, 'organization', 'org:org-1:2:41')).toBe(true);
		expect(isResumeCursor(org, 'organization', 'inbox:org-1:5')).toBe(false);
		expect(isResumeCursor(org, 'messaging', 'msg:org-1:b:3')).toBe(true);
		expect(isResumeCursor(org, 'messaging', 'msg:org-1:3')).toBe(false);
		expect(isResumeCursor(org, 'presence', 'org:org-1:live')).toBe(true);
	});
});

describe('mergeFeedCursor', () => {
	it('keeps non-resumable feeds (presence, work) on the open socket without rewinding on cursorless join', () => {
		expect(mergeFeedCursor(org, 'presence', 'org:org-1:live', undefined, true)).toEqual({
			cursor: 'org:org-1:live',
			rewind: false
		});
		expect(mergeFeedCursor(org, 'presence', 'presence:org-1:5', undefined, true)).toEqual({
			cursor: 'presence:org-1:5',
			rewind: false
		});
		expect(mergeFeedCursor(org, 'work', 'org:org-1:live', undefined, true)).toEqual({
			cursor: 'org:org-1:live',
			rewind: false
		});
	});

	it('preserves earliest-cursor and cursorless-rewind invariants for resumable organization and messaging feeds', () => {
		expect(mergeFeedCursor(org, 'organization', 'org:org-1:2:15', 'org:org-1:2:10', true)).toEqual({
			cursor: 'org:org-1:2:10',
			rewind: true
		});
		expect(mergeFeedCursor(org, 'organization', 'org:org-1:2:10', 'org:org-1:2:15', true)).toEqual({
			cursor: 'org:org-1:2:10',
			rewind: false
		});
		expect(mergeFeedCursor(org, 'organization', 'org:org-1:2:10', undefined, true)).toEqual({
			cursor: undefined,
			rewind: true
		});
		expect(mergeFeedCursor(org, 'organization', undefined, 'org:org-1:2:10', true)).toEqual({
			cursor: 'org:org-1:2:10',
			rewind: true
		});
		expect(mergeFeedCursor(org, 'organization', undefined, 'org:org-1:2:10', false)).toEqual({
			cursor: 'org:org-1:2:10',
			rewind: false
		});
		expect(mergeFeedCursor(org, 'messaging', 'msg:org-1:b1:20', 'msg:org-1:b1:12', true)).toEqual({
			cursor: 'msg:org-1:b1:12',
			rewind: true
		});
		expect(mergeFeedCursor(org, 'messaging', 'msg:org-1:b1:20', 'msg:org-1:b2:20', true)).toEqual({
			cursor: undefined,
			rewind: true
		});
		expect(mergeFeedCursor(org, 'messaging', 'msg:org-1:b1:20', undefined, true)).toEqual({
			cursor: undefined,
			rewind: true
		});
	});
});
