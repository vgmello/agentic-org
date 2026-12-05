import { describe, expect, it } from 'vitest';
import {
	isAfter,
	noteChanged,
	noteResync,
	noteShown,
	resetLiveTracking,
	shownPosition
} from './live';
import { liveState } from './live-state.svelte';

const at = (epoch: number, seq: number) => ({ epoch, seq });
let n = 0;
/** A fresh organization id per test: the module keeps state per organization. */
const fresh = () => `org-${++n}`;
const notice = (organization_id: string, epoch: number, seq: number) => ({
	organization_id,
	position: at(epoch, seq)
});
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

/** A reload that shows `position` once it has run (like a screen's load ending in noteShown). */
function reloader(organizationId: string, shows: () => ReturnType<typeof at>) {
	const calls = { count: 0 };
	return {
		calls,
		reload: async () => {
			calls.count++;
			await tick();
			noteShown(organizationId, shows());
		}
	};
}

describe('LIVE when the screens are behind the office', () => {
	it('orders positions by epoch, then seq', () => {
		expect(isAfter(at(1, 6), at(1, 5))).toBe(true);
		expect(isAfter(at(1, 5), at(1, 5))).toBe(false);
		expect(isAfter(at(1, 4), at(1, 5))).toBe(false);
		expect(isAfter(at(2, 1), at(1, 9))).toBe(true); // a new epoch is later whatever its seq
		expect(isAfter(at(1, 9), at(2, 1))).toBe(false);
	});

	it('reloads for a change after the one shown, not for one the screens already show', async () => {
		const id = fresh();
		noteShown(id, at(1, 5));
		const { reload, calls } = reloader(id, () => at(1, 6));
		noteChanged(notice(id, 1, 5), reload);
		noteChanged(notice(id, 1, 3), reload);
		await tick();
		expect(calls.count).toBe(0);
		noteChanged(notice(id, 1, 6), reload);
		await tick();
		await tick();
		expect(calls.count).toBe(1);
	});

	it('has nothing to refresh for an organization no screen loaded', async () => {
		const id = fresh();
		const { reload, calls } = reloader(id, () => at(9, 9));
		noteChanged(notice(id, 9, 9), reload);
		await tick();
		expect(calls.count).toBe(0);
	});

	it('answers a burst of changes with one reload at a time, and one more if the office moved on meanwhile', async () => {
		const id = fresh();
		noteShown(id, at(1, 1));
		let office = at(1, 3);
		const calls = { count: 0 };
		const reload = async () => {
			calls.count++;
			const seen = office; // the reload sees the office as it is when it starts
			await tick();
			noteShown(id, seen);
		};
		for (let seq = 2; seq <= 3; seq++) noteChanged(notice(id, 1, seq), reload);
		office = at(1, 30); // more changes land while that reload runs
		for (let seq = 4; seq <= 30; seq++) noteChanged(notice(id, 1, seq), reload);
		for (let i = 0; i < 6; i++) await tick();
		expect(calls.count).toBe(2); // the first, and one for everything that landed meanwhile (not 29)
		await tick();
		expect(calls.count).toBe(2);
	});

	it('stops when a reload shows nothing newer, and tries again on the next notice', async () => {
		const id = fresh();
		noteShown(id, at(1, 1));
		let showing = at(1, 1); // the office has not caught up
		const { reload, calls } = reloader(id, () => showing);
		noteChanged(notice(id, 1, 2), reload);
		await tick();
		await tick();
		await tick();
		expect(calls.count).toBe(1); // no loop
		showing = at(1, 3);
		noteChanged(notice(id, 1, 3), reload);
		await tick();
		await tick();
		expect(calls.count).toBe(2);
	});

	it('forgets what it was told once a reload shows nothing newer, so later loads do not reload again', async () => {
		const id = fresh();
		noteShown(id, at(1, 5));
		const { reload, calls } = reloader(id, () => at(1, 5)); // the office is behind what it told us
		noteChanged(notice(id, 1, 8), reload);
		for (let i = 0; i < 4; i++) await tick();
		expect(calls.count).toBe(1);
		noteShown(id, at(1, 5)); // the next page load
		noteShown(id, at(1, 5));
		for (let i = 0; i < 4; i++) await tick();
		expect(calls.count).toBe(1);
	});

	it('catches up a change told while the screens were still loading', async () => {
		const id = fresh();
		const { reload, calls } = reloader(id, () => at(1, 7));
		noteShown(id, at(1, 5));
		noteChanged(notice(id, 1, 7), reload); // starts a reload
		await tick();
		await tick();
		expect(calls.count).toBe(1);
		// A first load that ended before the change it was told about is caught up too.
		const other = fresh();
		const second = reloader(other, () => at(1, 9));
		noteChanged(notice(other, 1, 9), second.reload); // nothing shown yet: nothing to refresh
		noteShown(other, at(1, 8)); // the first load ends behind what we were told
		await tick();
		await tick();
		expect(second.calls.count).toBe(1);
	});

	it('keeps working after a reload that rejects', async () => {
		const id = fresh();
		noteShown(id, at(1, 1));
		noteChanged(notice(id, 1, 2), () => Promise.reject(new Error('the load failed')));
		for (let i = 0; i < 4; i++) await tick();
		const { reload, calls } = reloader(id, () => at(1, 3));
		noteChanged(notice(id, 1, 3), reload);
		for (let i = 0; i < 4; i++) await tick();
		expect(calls.count).toBe(1); // not stuck "running"
	});

	it('remembers when the structure was last loaded, for "showing what was loaded at"', () => {
		const id = fresh();
		expect(liveState.loadedAt[id]).toBeUndefined();
		const before = Date.now();
		noteShown(id, at(1, 1));
		expect(liveState.loadedAt[id].getTime()).toBeGreaterThanOrEqual(before);
		expect(shownPosition(id)).toEqual(at(1, 1));
	});

	it('handles resync notices with single-flight coalescing and ignores unloaded organizations', async () => {
		const unloaded = fresh();
		const unloadedCalls = { count: 0 };
		noteResync(unloaded, async () => {
			unloadedCalls.count++;
		});
		await tick();
		expect(unloadedCalls.count).toBe(0);

		const id = fresh();
		noteShown(id, at(1, 2));
		let seq = 3;
		const calls = { count: 0 };
		const reload = async () => {
			calls.count++;
			const next = seq++;
			await tick();
			noteShown(id, at(1, next));
		};
		// Burst of resyncs before reload finishes coalesces into at most one follow-up pass.
		noteResync(id, reload);
		noteResync(id, reload);
		noteResync(id, reload);
		for (let i = 0; i < 6; i++) await tick();
		expect(calls.count).toBe(2);

		resetLiveTracking();
		expect(shownPosition(id)).toBeUndefined();
	});

	it('isolates an in-flight reload from a subsequent session after resetLiveTracking', async () => {
		const id = fresh();
		noteShown(id, at(1, 1));
		let resolveOld!: () => void;
		const oldReloadCalls = { count: 0 };
		const oldReload = () => {
			oldReloadCalls.count++;
			return new Promise<void>((resolve) => {
				resolveOld = resolve;
			});
		};
		noteChanged(notice(id, 1, 2), oldReload);
		await tick();
		expect(oldReloadCalls.count).toBe(1);

		// Sign-out / account switch resets tracking while oldReload is still in flight.
		resetLiveTracking();
		noteShown(id, at(1, 1));
		let resolveNew!: () => void;
		const newReloadCalls = { count: 0 };
		const newReload = () => {
			newReloadCalls.count++;
			return new Promise<void>((resolve) => {
				resolveNew = resolve;
			});
		};
		noteChanged(notice(id, 1, 2), newReload);
		await tick();
		expect(newReloadCalls.count).toBe(1);

		// Settling oldReload must neither loop oldReload nor clear newReload's running lock.
		resolveOld();
		await tick();
		expect(oldReloadCalls.count).toBe(1);
		noteChanged(notice(id, 1, 3), newReload);
		await tick();
		expect(newReloadCalls.count).toBe(1); // still single-flight while newReload is active

		noteShown(id, at(1, 2));
		resolveNew();
		await tick();
		await tick();
		expect(newReloadCalls.count).toBe(2); // catches up seq 3 once newReload finishes
		noteShown(id, at(1, 3));
		resolveNew();
		await tick();
	});
});
