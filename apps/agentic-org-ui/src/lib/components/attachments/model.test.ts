import { describe, expect, it } from 'vitest';
import { attachmentLimitMessage } from './model';

describe('attachmentLimitMessage', () => {
	it('uses the singular for a one-file field', () => {
		expect(attachmentLimitMessage(1)).toBe('You can attach up to 1 file.');
	});

	it('uses the plural for larger limits', () => {
		expect(attachmentLimitMessage(10)).toBe('You can attach up to 10 files.');
	});
});
