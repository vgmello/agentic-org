import { describe, expect, it } from 'vitest';
import { createdId } from './commands';

describe('createdId', () => {
	it('returns the minted ID and refuses a completed create without one', () => {
		expect(createdId('0193a5c0-0000-7000-8000-000000000005')).toBe(
			'0193a5c0-0000-7000-8000-000000000005'
		);
		expect(() => createdId(undefined)).toThrow(
			expect.objectContaining({
				code: 'unavailable',
				message: "The change was made but its new ID wasn't returned. Refresh to see it."
			})
		);
	});
});
