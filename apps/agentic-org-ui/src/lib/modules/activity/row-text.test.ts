import { describe, expect, it } from 'vitest';
import { activityRowText } from './row-text';

describe('activityRowText', () => {
	it('fills {link} with the row subject title', () => {
		expect(
			activityRowText({
				text: 'is working on {link}',
				href: { path: '/work/T-14', label: 'T-14 Checkout page' }
			})
		).toBe('is working on T-14 Checkout page');
	});

	it('drops the token when the row has no subject, never showing it', () => {
		expect(activityRowText({ text: 'is working on {link}' })).toBe('is working on');
		expect(activityRowText({ text: 'assigned {link} to Kai' })).toBe('assigned to Kai');
	});

	it('leaves text without the token unchanged', () => {
		expect(activityRowText({ text: 'sent a message to Mira' })).toBe('sent a message to Mira');
	});
});
