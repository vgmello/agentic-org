import { describe, expect, it } from 'vitest';
import { shortDate } from './format';

describe('format', () => {
	it('writes a short date', () => {
		expect(shortDate('2026-11-08T10:00:00.000Z')).toBe('8 Nov');
	});
});
