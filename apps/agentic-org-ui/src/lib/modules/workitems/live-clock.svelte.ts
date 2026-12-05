import { createSubscriber } from 'svelte/reactivity';
import { appSession } from '$lib/platform/auth/app-session.svelte';

const DEFAULT_INTERVAL_MS = 30_000;

/**
 * Shared reactive wall-clock ticker for live task durations. Starts a single interval only while at
 * least one component reads `.nowMs`, clears it when the last reader unmounts, and resets cleanly
 * when the session ends.
 */
export class LiveClock {
	readonly #subscribe: () => void;
	#intervalMs: number;

	constructor(intervalMs = DEFAULT_INTERVAL_MS) {
		this.#intervalMs = intervalMs;
		this.#subscribe = createSubscriber((update) => {
			if (typeof window === 'undefined') return;
			let timer: ReturnType<typeof setInterval> | undefined = setInterval(update, this.#intervalMs);
			const stop = () => {
				if (timer !== undefined) {
					clearInterval(timer);
					timer = undefined;
				}
			};
			const stopSession = appSession.onSessionEnded(stop);
			return () => {
				stopSession();
				stop();
			};
		});
	}

	get nowMs(): number {
		this.#subscribe();
		return Date.now();
	}
}

export const liveClock = new LiveClock();
