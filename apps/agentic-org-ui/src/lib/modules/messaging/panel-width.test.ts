import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const sessionEndedListeners: (() => void)[] = [];
let mockCallerScope: string | null = 'inst-1:acct-alice';

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		get callerScope() {
			return mockCallerScope;
		},
		onSessionEnded(cb: () => void) {
			sessionEndedListeners.push(cb);
			return () => {
				const idx = sessionEndedListeners.indexOf(cb);
				if (idx >= 0) sessionEndedListeners.splice(idx, 1);
			};
		}
	}
}));

const {
	THREAD_PANEL_DEFAULT_WIDTH,
	THREAD_PANEL_MIN_WIDTH,
	clampPanelWidth,
	clearPanelWidth,
	computeMaxPanelWidth,
	readPanelWidth,
	writePanelWidth
} = await import('./panel-width');

function makeStorage() {
	const data = new Map<string, string>();
	return {
		data,
		getItem: (k: string) => data.get(k) ?? null,
		setItem: (k: string, v: string) => {
			data.set(k, v);
		},
		removeItem: (k: string) => {
			data.delete(k);
		}
	};
}

describe('thread panel-width persistence and clamping', () => {
	let storage: ReturnType<typeof makeStorage>;

	beforeEach(() => {
		mockCallerScope = 'inst-1:acct-alice';
		storage = makeStorage();
		vi.stubGlobal('window', { localStorage: storage });
	});

	afterEach(() => {
		vi.unstubAllGlobals();
	});

	it('clamps width to [380, maxWidth] and preserves >= 420px for the conversation stream', () => {
		expect(computeMaxPanelWidth(1440, 256)).toBe(764);
		expect(computeMaxPanelWidth(900, 256)).toBe(THREAD_PANEL_MIN_WIDTH);
		expect(clampPanelWidth(200, 764)).toBe(THREAD_PANEL_MIN_WIDTH);
		expect(clampPanelWidth(900, 764)).toBe(764);
		expect(clampPanelWidth(512.4, 764)).toBe(512);
		expect(clampPanelWidth(Number.NaN, 764)).toBe(THREAD_PANEL_DEFAULT_WIDTH);
	});

	it('persists, reads, rejects corrupt values, and sweeps on caller switch or session end', () => {
		expect(readPanelWidth()).toBeNull();
		writePanelWidth(496);
		expect(readPanelWidth()).toBe(496);

		// Below minimum or non-numeric storage values are ignored.
		storage.setItem('agentic-org.chat.panelWidth', '120');
		expect(readPanelWidth()).toBeNull();
		storage.setItem('agentic-org.chat.panelWidth', 'not-a-number');
		expect(readPanelWidth()).toBeNull();

		// Switching caller sweeps the prior caller's stored width.
		writePanelWidth(540);
		mockCallerScope = 'inst-1:acct-bob';
		expect(readPanelWidth()).toBeNull();

		// Signing out triggers the registered appSession.onSessionEnded() sweep.
		writePanelWidth(520);
		expect(readPanelWidth()).toBe(520);
		for (const listener of sessionEndedListeners) listener();
		expect(storage.data.size).toBe(0);
		expect(readPanelWidth()).toBeNull();

		clearPanelWidth();
		expect(storage.data.size).toBe(0);
	});
});
