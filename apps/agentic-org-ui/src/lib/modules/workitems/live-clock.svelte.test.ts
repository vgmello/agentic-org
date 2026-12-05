import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { LiveClock } from './live-clock.svelte';

const app = vi.hoisted(() => ({ sessionEnded: new Set<() => void>() }));
const sub = vi.hoisted(() => ({
	start: null as ((update: () => void) => void | (() => void)) | null
}));

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		onSessionEnded: (listener: () => void) => {
			app.sessionEnded.add(listener);
			return () => app.sessionEnded.delete(listener);
		}
	}
}));

vi.mock('svelte/reactivity', () => ({
	createSubscriber: (start: (update: () => void) => void | (() => void)) => {
		sub.start = start;
		return () => {};
	}
}));

beforeEach(() => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date('2026-12-05T01:00:00.000Z'));
	vi.stubGlobal('window', globalThis);
});

afterEach(() => {
	app.sessionEnded.clear();
	sub.start = null;
	vi.unstubAllGlobals();
	vi.useRealTimers();
});

describe('LiveClock', () => {
	it('ticks on its interval while subscribed and clears on unsubscribe', () => {
		const clock = new LiveClock(30_000);
		expect(clock.nowMs).toBe(Date.parse('2026-12-05T01:00:00.000Z'));
		expect(sub.start).not.toBeNull();

		const update = vi.fn();
		const teardown = sub.start!(update);
		expect(app.sessionEnded.size).toBe(1);

		vi.advanceTimersByTime(60_000);
		expect(update).toHaveBeenCalledTimes(2);
		expect(clock.nowMs).toBe(Date.parse('2026-12-05T01:01:00.000Z'));

		teardown?.();
		expect(app.sessionEnded.size).toBe(0);
		vi.advanceTimersByTime(60_000);
		expect(update).toHaveBeenCalledTimes(2);
	});

	it('stops its interval when the session ends', () => {
		new LiveClock(30_000);
		const update = vi.fn();
		const teardown = sub.start!(update);

		for (const listener of app.sessionEnded) listener();
		vi.advanceTimersByTime(90_000);
		expect(update).not.toHaveBeenCalled();

		teardown?.();
		expect(app.sessionEnded.size).toBe(0);
	});
});
