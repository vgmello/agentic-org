import { describe, expect, it } from 'vitest';
import { organizationFeedCursor, organizationFeedPosition } from './event-cursor';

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
