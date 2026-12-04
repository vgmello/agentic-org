import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SessionState } from './session-controller';

let capturedChanged: ((next: SessionState) => void) | undefined;

vi.mock('./session-controller', () => ({
	createSessionController: vi.fn((opts: { changed: (next: SessionState) => void }) => {
		capturedChanged = opts.changed;
		return {
			boot: vi.fn().mockResolvedValue(undefined)
		};
	})
}));
vi.mock('./session-store', () => ({
	createSessionStore: vi.fn(() => ({}))
}));
vi.mock('./session-gateway', () => ({
	createSessionGateway: vi.fn(() => ({}))
}));
vi.mock('../http/json-http', () => ({
	createJsonHttp: vi.fn(() => ({})),
	createAuthlessJsonHttp: vi.fn(() => ({})),
	createGatewayPublicHttp: vi.fn(() => ({}))
}));

const UUID_V7_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

function signedIn(instanceId: string, accountId: string, serverTimeMs?: number): SessionState {
	return {
		kind: 'signed-in',
		session: {
			instance_id: instanceId,
			server_time_ms: serverTimeMs,
			account: { id: accountId, name: accountId },
			admin: true,
			organizations: []
		}
	} as unknown as SessionState;
}

beforeEach(() => {
	vi.resetModules();
});

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

function uuidTime(id: string): number {
	return Number.parseInt(id.replaceAll('-', '').slice(0, 12), 16);
}

describe('appSession store', () => {
	it('uses the signed-in server clock and resets it on account switch and sign-out', async () => {
		vi.stubGlobal('location', { origin: 'http://127.0.0.1:5173' });
		vi.stubGlobal('indexedDB', {});
		vi.stubGlobal('navigator', { locks: {} });
		vi.stubGlobal(
			'BroadcastChannel',
			class FakeBroadcastChannel {
				close() {}
			}
		);
		const { appSession } = await import('./app-session.svelte');
		const { newUuidV7 } = await import('../http/clock');
		appSession.controller();
		const local = 1_760_000_600_000;
		const server = local - 600_000;
		vi.spyOn(Date, 'now').mockReturnValue(local);
		vi.spyOn(performance, 'now').mockReturnValue(100);
		try {
			capturedChanged!(signedIn('inst-1', 'acct-1', server));
			expect(uuidTime(newUuidV7())).toBe(server);
			expect(uuidTime(appSession.newOperationId())).toBe(server);
			capturedChanged!(signedIn('inst-1', 'acct-2', server + 1000));
			expect(uuidTime(newUuidV7())).toBe(server + 1000);
			capturedChanged!({ kind: 'signed-out', reason: 'signed-out' } as SessionState);
			expect(uuidTime(appSession.newOperationId())).toBe(local);
		} finally {
			capturedChanged!({ kind: 'signed-out', reason: 'signed-out' } as SessionState);
		}
	});

	it.each([NaN, -1, 1.5, 2 ** 48])(
		'clears prior calibration and notifies state listeners for invalid server time %s',
		async (invalid) => {
			vi.stubGlobal('location', { origin: 'http://127.0.0.1:5173' });
			vi.stubGlobal('indexedDB', {});
			vi.stubGlobal('navigator', { locks: {} });
			vi.stubGlobal(
				'BroadcastChannel',
				class FakeBroadcastChannel {
					close() {}
				}
			);
			const { appSession } = await import('./app-session.svelte');
			const { newUuidV7 } = await import('../http/clock');
			appSession.controller();
			const local = 1_760_000_600_000;
			vi.spyOn(Date, 'now').mockReturnValue(local);
			capturedChanged!(signedIn('inst-1', 'acct-1', local - 600_000));
			const seen = vi.fn();
			const stop = appSession.onStateChanged(seen);
			try {
				const next = signedIn('inst-1', 'acct-2', invalid);
				expect(() => capturedChanged!(next)).not.toThrow();
				expect(uuidTime(newUuidV7())).toBe(local);
				expect(uuidTime(appSession.newOperationId())).toBe(local);
				expect(seen).toHaveBeenCalledExactlyOnceWith(next);
			} finally {
				stop();
				capturedChanged!({ kind: 'signed-out', reason: 'signed-out' } as SessionState);
			}
		}
	);

	it('mints canonical UUIDv7 operation IDs and fires onSessionEnded on account switch and sign-out only', async () => {
		vi.stubGlobal('location', { origin: 'http://127.0.0.1:5173' });
		vi.stubGlobal('indexedDB', {});
		vi.stubGlobal('navigator', { locks: {} });
		vi.stubGlobal(
			'BroadcastChannel',
			class FakeBroadcastChannel {
				close() {}
			}
		);

		const { appSession } = await import('./app-session.svelte');
		expect(appSession.state.kind).toBe('loading');
		expect(appSession.callerScope).toBeUndefined();
		expect(appSession.authEnabled).toBe(true);
		expect(appSession.newOperationId()).toMatch(UUID_V7_RE);

		const ended = vi.fn();
		const stopA = appSession.onSessionEnded(ended);
		const stopB = appSession.onSessionEnded(ended);

		appSession.controller();
		expect(capturedChanged).toBeTypeOf('function');
		const baseGen = appSession.sessionGeneration;

		// Initial sign-in does not trigger onSessionEnded.
		capturedChanged!(signedIn('inst-1', 'acct-1'));
		expect(appSession.callerScope).toBe('inst-1:acct-1');
		expect(ended).not.toHaveBeenCalled();
		expect(appSession.sessionGeneration).toBe(baseGen);

		// Same-account reauth / refresh does not clear session state.
		capturedChanged!(signedIn('inst-1', 'acct-1'));
		expect(ended).not.toHaveBeenCalled();
		expect(appSession.sessionGeneration).toBe(baseGen);

		// Account switch fires onSessionEnded once (no duplicate registration) and increments sessionGeneration.
		capturedChanged!(signedIn('inst-1', 'acct-2'));
		expect(appSession.callerScope).toBe('inst-1:acct-2');
		expect(ended).toHaveBeenCalledTimes(1);
		expect(ended).toHaveBeenLastCalledWith('inst-1:acct-1');
		expect(appSession.sessionGeneration).toBe(baseGen + 1);

		// Sign-out fires onSessionEnded for the departing caller and increments sessionGeneration.
		capturedChanged!({ kind: 'signed-out', reason: 'signed-out' } as SessionState);
		expect(appSession.callerScope).toBeUndefined();
		expect(ended).toHaveBeenCalledTimes(2);
		expect(ended).toHaveBeenLastCalledWith('inst-1:acct-2');
		expect(appSession.sessionGeneration).toBe(baseGen + 2);

		stopA();
		stopB();

		// Unsubscribed listener does not fire on subsequent transitions.
		capturedChanged!(signedIn('inst-1', 'acct-3'));
		capturedChanged!({ kind: 'signed-out', reason: 'signed-out' } as SessionState);
		expect(ended).toHaveBeenCalledTimes(2);
	});

	it('preserves session object identity across duplicate reauth events and rotates identity on fresh sign-in', async () => {
		vi.stubGlobal('location', { origin: 'http://127.0.0.1:5173' });
		vi.stubGlobal('indexedDB', {});
		vi.stubGlobal('navigator', { locks: {} });
		vi.stubGlobal(
			'BroadcastChannel',
			class FakeBroadcastChannel {
				close() {}
			}
		);

		const { appSession } = await import('./app-session.svelte');
		appSession.controller();

		// Matches session-controller.ts: publish() freezes every SessionState object.
		const s1 = Object.freeze(signedIn('inst-1', 'acct-1'));
		const s1ExpiredA = Object.freeze({ ...s1, reauth: 'session_ended' }) as SessionState;
		const s1ExpiredB = Object.freeze({ ...s1, reauth: 'session_ended' }) as SessionState;

		capturedChanged!(s1ExpiredA);
		expect(appSession.state.kind).toBe('signed-in');
		const firstToken = appSession.state.kind === 'signed-in' ? appSession.state.session : undefined;
		expect(firstToken).toBeDefined();

		// Duplicate reauth on the same expired session keeps the same token so "Not now" dismissal holds.
		capturedChanged!(s1ExpiredB);
		const dupToken = appSession.state.kind === 'signed-in' ? appSession.state.session : undefined;
		expect(dupToken).toBe(firstToken);

		// A fresh sign-in followed by a later expiry mints a distinct session reference so the modal reopens.
		const s2 = Object.freeze(signedIn('inst-1', 'acct-1'));
		capturedChanged!(s2);
		const s2Expired = Object.freeze({ ...s2, reauth: 'session_ended' }) as SessionState;
		capturedChanged!(s2Expired);
		const secondToken =
			appSession.state.kind === 'signed-in' ? appSession.state.session : undefined;
		expect(secondToken).toBeDefined();
		expect(secondToken).not.toBe(firstToken);
	});

	it('a throwing state listener skips neither sign-out cleanup nor the other listeners', async () => {
		vi.stubGlobal('location', { origin: 'http://127.0.0.1:5173' });
		vi.stubGlobal('indexedDB', {});
		vi.stubGlobal('navigator', { locks: {} });
		vi.stubGlobal(
			'BroadcastChannel',
			class FakeBroadcastChannel {
				close() {}
			}
		);
		const { appSession } = await import('./app-session.svelte');
		appSession.controller();
		capturedChanged!(signedIn('inst-9', 'acct-9'));
		const ended = vi.fn();
		const seen: unknown[] = [];
		const stops = [
			appSession.onSessionEnded(ended),
			appSession.onStateChanged(() => {
				throw new Error('listener failed');
			}),
			appSession.onStateChanged((next) => seen.push([next.kind, appSession.callerScope]))
		];

		capturedChanged!({ kind: 'signed-out', reason: 'signed-out' } as SessionState);
		expect(ended).toHaveBeenCalledExactlyOnceWith('inst-9:acct-9');
		expect(appSession.callerScope).toBeUndefined();
		expect(seen).toEqual([['signed-out', undefined]]);
		stops.forEach((stop) => stop());
	});
});
