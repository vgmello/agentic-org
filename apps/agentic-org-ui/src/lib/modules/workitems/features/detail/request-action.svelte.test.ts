// @vitest-environment vitest-client-environment
import { describe, expect, it, vi } from 'vitest';
import { RequestActionState } from './request-action.svelte';

const Fake = (() => {}) as never;

describe('RequestActionState', () => {
	it('after close the opener reopens without reloading', async () => {
		const load = vi.fn(async () => ({ default: Fake }));
		const s = new RequestActionState(load);
		await s.open('changes');
		expect([s.action, s.dialog]).toEqual(['changes', Fake]);
		s.close();
		expect(s.action).toBeUndefined();
		await s.open('merge');
		expect(s.action).toBe('merge');
		expect(load).toHaveBeenCalledTimes(1);
	});

	it('a failed load clears the action, reports it, and a retry recovers', async () => {
		const load = vi
			.fn<() => Promise<{ default: never }>>()
			.mockRejectedValueOnce(new Error('chunk'))
			.mockResolvedValueOnce({ default: Fake });
		const s = new RequestActionState(load);
		await s.open('merge');
		expect(s.action).toBeUndefined();
		expect(s.loadError).toMatch(/Try again/);
		await s.open('merge');
		expect([s.action, s.loadError, s.dialog]).toEqual(['merge', undefined, Fake]);
	});
});
