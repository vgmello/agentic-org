import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { NotDispatchedError } from '$lib/platform/http/errors';
import type { LocalDomainView } from '../../types';
import { createLocalDomainController } from './local-domain-controller.svelte';

function makeView(overrides: Partial<LocalDomainView> = {}): LocalDomainView {
	return {
		enabled: false,
		domain: 'app.agentic-org.internal',
		origin: 'https://app.agentic-org.internal',
		active_origin: 'http://127.0.0.1:4190',
		switcher_url: 'https://agentic-org.internal/__hqs',
		os_dns_configured: true,
		os_socket_activation_installed: true,
		os_socket_activation_active: true,
		os_ca_trusted: true,
		router_running: true,
		route_registered: false,
		pending: false,
		issues: [],
		...overrides
	};
}

function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (reason?: unknown) => void;
	const promise = new Promise<T>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}

describe('createLocalDomainController', () => {
	beforeEach(() => {
		vi.useFakeTimers();
	});

	afterEach(() => {
		vi.useRealTimers();
	});

	it('aborts superseded loads and ignores stale responses', async () => {
		const first = deferred<LocalDomainView>();
		const second = deferred<LocalDomainView>();
		const signals: (AbortSignal | undefined)[] = [];
		const localDomainStatus = vi
			.fn()
			.mockImplementationOnce((signal?: AbortSignal) => {
				signals.push(signal);
				return first.promise;
			})
			.mockImplementationOnce((signal?: AbortSignal) => {
				signals.push(signal);
				return second.promise;
			});

		const controller = createLocalDomainController({
			api: {
				localDomainStatus,
				localDomainEnable: vi.fn(),
				localDomainDisable: vi.fn()
			},
			onSessionEnded: () => () => {}
		});

		const p1 = controller.load();
		const p2 = controller.recheck();
		expect(signals[0]?.aborted).toBe(true);
		expect(signals[1]?.aborted).toBe(false);

		second.resolve(makeView({ domain: 'fresh.agentic-org.internal' }));
		await p2;
		first.resolve(makeView({ domain: 'stale.agentic-org.internal' }));
		await p1;

		expect(controller.view?.domain).toBe('fresh.agentic-org.internal');
		controller.dispose();
	});

	it('clears busy flags when recheck and enable supersede each other (no deadlock)', async () => {
		const pendingEnable = deferred<LocalDomainView>();
		const pendingRecheck = deferred<LocalDomainView>();
		const localDomainEnable = vi
			.fn()
			.mockImplementationOnce(() => pendingEnable.promise)
			.mockResolvedValueOnce(
				makeView({
					enabled: true,
					route_registered: true,
					active_origin: 'https://app.agentic-org.internal'
				})
			);
		const localDomainStatus = vi
			.fn()
			.mockResolvedValueOnce(makeView())
			.mockImplementationOnce(() => pendingRecheck.promise);

		const controller = createLocalDomainController({
			api: {
				localDomainStatus,
				localDomainEnable,
				localDomainDisable: vi.fn()
			},
			onSessionEnded: () => () => {}
		});

		await controller.load();

		// Start enable, then supersede it with recheck -> mutating must reset cleanly.
		const enableP = controller.enable();
		expect(controller.mutating).toBe('enable');
		const recheckP = controller.recheck();
		expect(controller.mutating).toBeNull();
		expect(controller.rechecking).toBe(true);

		// Supersede pending recheck with a fresh enable -> rechecking must reset and enable succeeds.
		const secondEnableP = controller.enable();
		expect(controller.rechecking).toBe(false);
		await secondEnableP;
		expect(controller.mutating).toBeNull();
		expect(controller.domainState).toBe('enabled');

		pendingEnable.resolve(makeView());
		pendingRecheck.resolve(makeView());
		await Promise.all([enableP, recheckP]);
		controller.dispose();
	});

	it('sets pollTimedOut instead of false-positive swapCompleted when maxPolls is exhausted', async () => {
		const localDomainStatus = vi.fn().mockResolvedValue(makeView({ pending: true }));
		const localDomainEnable = vi.fn().mockResolvedValue(makeView({ pending: true }));

		const controller = createLocalDomainController({
			api: {
				localDomainStatus,
				localDomainEnable,
				localDomainDisable: vi.fn()
			},
			pollIntervalMs: 200,
			maxPolls: 2,
			onSessionEnded: () => () => {}
		});

		await controller.enable();
		expect(controller.pollTimedOut).toBe(false);

		await vi.advanceTimersByTimeAsync(200);
		expect(controller.pollTimedOut).toBe(false);

		await vi.advanceTimersByTimeAsync(200);
		expect(controller.pollTimedOut).toBe(true);
		expect(controller.swapCompleted).toBeUndefined();

		controller.dispose();
	});

	it('surfaces actionError (never swapCompleted) on pre-202 mutation transport or NotDispatched errors', async () => {
		const localDomainEnable = vi
			.fn()
			.mockRejectedValueOnce(new NotDispatchedError('invalid session proof'))
			.mockRejectedValueOnce(new TypeError('Failed to fetch'));

		const controller = createLocalDomainController({
			api: {
				localDomainStatus: vi.fn().mockResolvedValue(makeView()),
				localDomainEnable,
				localDomainDisable: vi.fn()
			},
			onSessionEnded: () => () => {}
		});

		await controller.load();

		await controller.enable();
		expect(controller.actionError).toBeDefined();
		expect(controller.swapCompleted).toBeUndefined();

		await controller.enable();
		expect(controller.actionError).toBeDefined();
		expect(controller.swapCompleted).toBeUndefined();

		controller.dispose();
	});

	it('polls boundedly while pending and completes cleanly once settled', async () => {
		const localDomainStatus = vi
			.fn()
			.mockResolvedValueOnce(makeView({ pending: false }))
			.mockResolvedValueOnce(makeView({ pending: true }))
			.mockResolvedValueOnce(
				makeView({
					enabled: true,
					route_registered: true,
					active_origin: 'https://app.agentic-org.internal',
					pending: false
				})
			);
		const localDomainEnable = vi.fn().mockResolvedValue(makeView({ pending: true }));

		const controller = createLocalDomainController({
			api: {
				localDomainStatus,
				localDomainEnable,
				localDomainDisable: vi.fn()
			},
			pollIntervalMs: 500,
			maxPolls: 5,
			onSessionEnded: () => () => {}
		});

		await controller.load();
		await controller.enable();
		expect(controller.domainState).toBe('transitioning');

		await vi.advanceTimersByTimeAsync(500);
		expect(controller.domainState).toBe('transitioning');

		await vi.advanceTimersByTimeAsync(500);
		expect(controller.domainState).toBe('enabled');
		expect(controller.swapCompleted).toBeUndefined();

		controller.dispose();
	});

	it('shows calm swapCompleted when old listener drops during pending swap, but shows error on API 500', async () => {
		const localDomainStatus = vi
			.fn()
			.mockResolvedValueOnce(makeView({ active_origin: 'http://127.0.0.1:4190' }))
			.mockRejectedValueOnce(new TypeError('Failed to fetch'));
		const localDomainEnable = vi
			.fn()
			.mockRejectedValueOnce({ source: 'api', code: 'unavailable', message: 'server error' })
			.mockResolvedValueOnce(makeView({ pending: true }));

		const controller = createLocalDomainController({
			api: {
				localDomainStatus,
				localDomainEnable,
				localDomainDisable: vi.fn()
			},
			pollIntervalMs: 500,
			maxPolls: 5,
			onSessionEnded: () => () => {}
		});

		await controller.load();

		// Structured API error must surface as actionError, not a false swap success.
		await controller.enable();
		expect(controller.actionError).toBeDefined();
		expect(controller.swapCompleted).toBeUndefined();

		// Pending swap followed by network drop transitions calmly to swapCompleted with target origin.
		await controller.enable();
		await vi.advanceTimersByTimeAsync(500);
		expect(controller.swapCompleted).toEqual({
			action: 'enable',
			targetOrigin: 'https://app.agentic-org.internal'
		});
		expect(controller.actionError).toBeUndefined();

		controller.dispose();
	});

	it('preserves savedHttpOrigin across enable and disable swap drop', async () => {
		const localDomainStatus = vi
			.fn()
			.mockResolvedValueOnce(makeView({ active_origin: 'http://127.0.0.1:4190' }))
			.mockRejectedValueOnce(new TypeError('Connection closed'));
		const localDomainEnable = vi.fn().mockResolvedValue(
			makeView({
				enabled: true,
				route_registered: true,
				active_origin: 'https://app.agentic-org.internal'
			})
		);
		const localDomainDisable = vi.fn().mockResolvedValue(
			makeView({
				enabled: true,
				pending: true,
				active_origin: 'https://app.agentic-org.internal'
			})
		);

		const controller = createLocalDomainController({
			api: { localDomainStatus, localDomainEnable, localDomainDisable },
			pollIntervalMs: 300,
			onSessionEnded: () => () => {}
		});

		await controller.load();
		await controller.enable();
		await controller.disable();
		expect(controller.pendingTargetOrigin).toBe('http://127.0.0.1:4190');
		await vi.advanceTimersByTimeAsync(300);

		expect(controller.swapCompleted).toEqual({
			action: 'disable',
			targetOrigin: 'http://127.0.0.1:4190'
		});

		controller.dispose();
	});

	it('aborts in-flight requests and resets state on session end and dispose', async () => {
		let sessionEndedCb: (() => void) | undefined;
		let capturedSignal: AbortSignal | undefined;
		const inflight = deferred<LocalDomainView>();
		const unsubscribe = vi.fn();

		const controller = createLocalDomainController({
			api: {
				localDomainStatus: vi.fn((signal?: AbortSignal) => {
					capturedSignal = signal;
					return inflight.promise;
				}),
				localDomainEnable: vi.fn(),
				localDomainDisable: vi.fn()
			},
			onSessionEnded: (cb) => {
				sessionEndedCb = cb;
				return unsubscribe;
			}
		});

		const loadPromise = controller.load();
		expect(capturedSignal?.aborted).toBe(false);

		sessionEndedCb?.();
		expect(capturedSignal?.aborted).toBe(true);
		expect(controller.view).toBeUndefined();
		expect(controller.loading).toBe(false);

		inflight.resolve(makeView());
		await loadPromise;
		expect(controller.view).toBeUndefined();

		controller.dispose();
		expect(unsubscribe).toHaveBeenCalledTimes(1);
	});
});
