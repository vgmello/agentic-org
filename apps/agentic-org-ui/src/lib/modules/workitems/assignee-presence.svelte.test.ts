// @vitest-environment vitest-client-environment
import { flushSync } from 'svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { Choices } from './types';

const choices = {
	teams: [],
	projects: [],
	organizationName: 'Acme',
	employees: [{ id: 'kai' }, { id: 'ana' }]
} as unknown as Choices;

let imports = 0;
let failNext = false;
const words = vi.fn(() => ({ kai: 'working' as const }));

const mockStore = () =>
	vi.doMock('$lib/platform/auth/presence-api', () => {
		imports++;
		if (failNext) {
			failNext = false;
			throw new Error('chunk failed');
		}
		return { memberPresence: { words } };
	});

const settle = () => new Promise((r) => setTimeout(r, 0));

describe('withAssigneePresence', () => {
	beforeEach(() => {
		vi.resetModules();
		imports = 0;
		words.mockClear();
		mockStore();
	});

	it('returns the choices unchanged and loads the store once, then adds presence words', async () => {
		const { withAssigneePresence } = await import('./assignee-presence.svelte');
		expect(withAssigneePresence(choices, 'org-1')).toBe(choices);
		expect(withAssigneePresence(choices, 'org-1')).toBe(choices);
		await settle();
		flushSync();
		expect(imports).toBe(1);
		const shown = withAssigneePresence(choices, 'org-1');
		expect(words).toHaveBeenCalledWith('org-1');
		expect(shown.employees).toEqual([{ id: 'kai', availability: 'Working' }, { id: 'ana' }]);
	});

	it('a failed load retries on the next call, not in a loop', async () => {
		failNext = true;
		const { withAssigneePresence } = await import('./assignee-presence.svelte');
		expect(withAssigneePresence(choices, 'org-1')).toBe(choices);
		await vi.waitFor(() => expect(imports).toBe(1));
		await settle();
		expect(withAssigneePresence(choices, 'org-1')).toBe(choices);
		await vi.waitFor(() => expect(imports).toBe(2));
		await settle();
		expect(withAssigneePresence(choices, 'org-1').employees[0]).toEqual({
			id: 'kai',
			availability: 'Working'
		});
	});
});
