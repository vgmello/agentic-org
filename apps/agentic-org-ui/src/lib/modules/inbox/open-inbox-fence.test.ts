import { describe, expect, it } from 'vitest';
import { OpenInboxFence, withoutOpenInbox } from './open-inbox-fence';

type Row = { id: string; fromOpenInbox?: true };
const open: Row = { id: 'open', fromOpenInbox: true };
const other: Row = { id: 'other' };

describe('OpenInboxFence', () => {
	it('admits every row before any refusal', () => {
		const fence = new OpenInboxFence();
		const rows = [open, other];
		expect(fence.admits(1, open)).toBe(true);
		expect(fence.admit(1, rows)).toBe(rows);
	});

	it('keeps Open Inbox rows of fenced reads out and lets later reads show them', () => {
		const fence = new OpenInboxFence();
		fence.fence(3);
		for (const read of [1, 3]) {
			expect(fence.admits(read, open)).toBe(false);
			expect(fence.admits(read, other)).toBe(true);
			expect(fence.admit(read, [open, other])).toEqual([other]);
		}
		const later = [open, other];
		expect(fence.admits(4, open)).toBe(true);
		expect(fence.admit(4, later)).toBe(later);
	});

	it('drops only what the Open Inbox supplied from shown rows', () => {
		const unflagged: Row = { id: 'unflagged', fromOpenInbox: undefined };
		expect(withoutOpenInbox([open, other, unflagged])).toEqual([other, unflagged]);
	});
});
