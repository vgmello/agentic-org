import { describe, expect, it, vi } from 'vitest';

const { page } = vi.hoisted(() => ({ page: { url: new URL('http://x/settings/processes') } }));
let onNavigate: (nav: { to: { url: URL } }) => void = () => {};
vi.mock('$app/state', () => ({ page }));
vi.mock('$app/navigation', () => ({
	afterNavigate: (callback: typeof onNavigate) => {
		onNavigate = callback;
	}
}));
function navigated(path = '/teams') {
	page.url = new URL(`http://x${path}`);
	onNavigate({ to: { url: page.url } });
}
import { navFold } from './nav-fold.svelte';

function setup(saved: boolean, landed: boolean) {
	page.url = new URL('http://x/settings/processes');
	const store = { open: saved, saves: 0, onSection: landed };
	const fold = navFold(
		() => store.open,
		() => {
			store.open = !store.open;
			store.saves++;
		},
		() => store.onSection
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
	});

	it('opens when navigating into the section and returns to the saved state on leaving', () => {
		const { store, fold } = setup(false, false);
		expect(fold.shown).toBe(false);
		store.onSection = true;
		expect([fold.shown, store.saves]).toEqual([true, 0]);
		store.onSection = false;
		expect([fold.shown, store.saves]).toEqual([false, 0]);
	});

	it('saves a toggle on the section and keeps it until the person leaves', () => {
		const { store, fold } = setup(false, true);
		fold.toggle();
		expect([fold.shown, store.open, store.saves]).toEqual([false, false, 0]);
		fold.toggle();
		expect([fold.shown, store.open, store.saves]).toEqual([true, true, 1]);
		fold.toggle();
		expect([fold.shown, store.open, store.saves]).toEqual([false, false, 2]);
		store.onSection = false;
		expect(fold.shown).toBe(false);
		store.onSection = true;
		navigated();
		expect(fold.shown).toBe(true);
	});

	it('opens for the visit when navigating to another page of the section after a fold', () => {
		const { store, fold } = setup(true, true);
		fold.toggle();
		expect([fold.shown, store.open]).toEqual([false, false]);
		navigated();
		expect([fold.shown, store.open, store.saves]).toEqual([true, false, 1]);
	});

	it('opens for the visit after a fold, leaving and coming back without reading the fold', () => {
		const { store, fold } = setup(true, true);
		fold.toggle();
		store.onSection = false;
		navigated();
		store.onSection = true;
		navigated();
		expect(fold.shown).toBe(true);
		fold.toggle();
		expect([fold.shown, store.open]).toEqual([false, false]);
	});

	it('keeps a fold through a query-only change and opens on another section page', () => {
		const { fold } = setup(true, true);
		fold.toggle();
		navigated('/settings/processes?tab=standard');
		expect(fold.shown).toBe(false);
		navigated('/teams');
		expect(fold.shown).toBe(true);
	});
});
