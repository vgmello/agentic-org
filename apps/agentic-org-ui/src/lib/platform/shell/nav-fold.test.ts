import { describe, expect, it } from 'vitest';
import { navFold } from './nav-fold.svelte';

function setup(saved: boolean, landed: boolean) {
	const store = { open: saved, saves: 0 };
	const fold = navFold(
		() => store.open,
		() => {
			store.open = !store.open;
			store.saves++;
		},
		landed
	);
	return { store, fold };
}

describe('navFold', () => {
	it('follows and toggles the saved state off the section', () => {
		const { store, fold } = setup(false, false);
		expect(fold.shown).toBe(false);
		fold.toggle();
		expect([fold.shown, store.saves]).toEqual([true, 1]);
	});

	it('opens for the visit without saving when landing on the section', () => {
		const { store, fold } = setup(false, true);
		expect([fold.shown, store.saves]).toEqual([true, 0]);
		fold.toggle();
		expect([fold.shown, store.open, store.saves]).toEqual([false, false, 0]);
		fold.toggle();
		expect([fold.shown, store.saves]).toEqual([true, 1]);
	});
});
