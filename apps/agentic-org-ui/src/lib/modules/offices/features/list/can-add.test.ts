import { describe, expect, it } from 'vitest';
import { canAddOnInstanceFor } from './can-add';

describe('canAddOnInstanceFor', () => {
	const routed = { supports: () => true };
	const unrouted = { supports: (m: string) => m !== 'addOnInstance' };

	it('shows the control to the administrator when the route exists', () => {
		expect(canAddOnInstanceFor(true, routed)).toBe(true);
	});
	it('hides it from a plain member', () => {
		expect(canAddOnInstanceFor(false, routed)).toBe(false);
	});
	it('hides it even from the administrator while the route is missing', () => {
		expect(canAddOnInstanceFor(true, unrouted)).toBe(false);
	});
});
