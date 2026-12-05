import { beforeEach, describe, expect, it, vi } from 'vitest';
import { AgentSetupController } from './agent-setup.svelte';
import type { WireConnection, WireProfile } from './http-wire';
import { createSetupReaders, type SetupReaders, type WireBinding } from './setup-readers';
import type { CliRuntimesResult } from './types';

const sessionEnded = vi.hoisted(() => new Set<() => void>());
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		onSessionEnded: (listener: () => void) => {
			sessionEnded.add(listener);
			return () => sessionEnded.delete(listener);
		},
		controller: () => ({ read: () => Promise.reject(new Error('unused')) })
	}
}));

beforeEach(() => sessionEnded.clear());

const conn: WireConnection = {
	id: 'c1',
	revision: 1,
	key: 'claude-team',
	name: 'Claude Code',
	providerType: 'anthropic',
	authMode: 'subscription_cli',
	runtimeDriver: 'claude',
	enabled: true,
	archived: false,
	maxConcurrentTurns: 2
};
const profile: WireProfile = {
	id: 'p1',
	name: 'Default',
	connectionIds: ['c1', 'gone'],
	archived: false
};
const binding: WireBinding = {
	officeId: 'o1',
	connectionId: 'c1',
	status: 'ready',
	stale: false,
	modelIds: ['m1', 'm2']
};
const cliResult: CliRuntimesResult = {
	officeId: 'o1',
	runtimes: [
		{
			runtimeId: 'claude',
			displayName: 'Claude Code',
			binaryName: 'claude',
			protocol: 'stream_json',
			providerType: 'anthropic',
			installed: true,
			binaryPath: '/usr/local/bin/claude'
		},
		{
			runtimeId: 'gemini',
			displayName: 'Gemini CLI',
			binaryName: 'gemini',
			protocol: 'acp',
			providerType: 'google',
			installed: false
		}
	]
};

interface Call {
	org: string;
	includeArchived?: boolean;
	signal: AbortSignal | undefined;
	resolve(): void;
	reject(e: unknown): void;
}

/** Readers whose calls settle when the test says so. */
function setup(org = 'org-1') {
	const state = { org };
	const calls: Call[] = [];
	const cliCalls: Call[] = [];
	const readers: SetupReaders = {
		readConnections: (o, options) =>
			new Promise((resolve, reject) => {
				calls.push({
					org: o,
					includeArchived: options?.includeArchived,
					signal: options?.signal,
					resolve: () => resolve([conn]),
					reject
				});
			}),
		readProfiles: () => Promise.resolve([profile]),
		readBindings: () => Promise.resolve([binding]),
		readCliRuntimes: (o, options) =>
			new Promise((resolve, reject) => {
				cliCalls.push({
					org: o,
					signal: options?.signal,
					resolve: () => resolve(cliResult),
					reject
				});
			})
	};
	const controller = new AgentSetupController({ organizationId: () => state.org, readers });
	return { controller, calls, cliCalls, state };
}
const flush = () => new Promise((r) => setTimeout(r, 0));

describe('AgentSetupController', () => {
	it('loads to ready with presented connections and profiles', async () => {
		const { controller, calls } = setup();
		expect(controller.state).toEqual({ phase: 'loading' });
		controller.sync();
		calls[0]!.resolve();
		await flush();
		expect(controller.state).toEqual({ phase: 'ready' });
		expect(controller.connections).toEqual([
			{
				id: 'c1',
				revision: 1,
				slug: 'claude-team',
				provider: 'claude',
				providerType: 'anthropic',
				authMode: 'subscription_cli',
				displayName: 'Claude Code',
				enabled: true,
				archived: false,
				maxConcurrentTurns: 2,
				offices: [{ officeId: 'o1', status: 'ready', stale: false, modelCount: 2 }],
				discoveredModelCount: 2
			}
		]);
		expect(controller.profiles).toHaveLength(1);
		expect(controller.profiles[0]).toMatchObject({ id: 'p1', readyCount: 1, models: null });
		expect(controller.profiles[0]!.connections.map((c) => c.known)).toEqual([true, false]);
	});

	it('aborts a superseded reload and ignores its late result', async () => {
		const { controller, calls } = setup();
		controller.sync();
		controller.reload();
		expect(calls[0]!.signal?.aborted).toBe(true);
		expect(calls[1]!.signal?.aborted).toBe(false);
		calls[0]!.resolve();
		await flush();
		expect(controller.state).toEqual({ phase: 'loading' });
		expect(controller.connections).toEqual([]);
		calls[1]!.resolve();
		await flush();
		expect(controller.state).toEqual({ phase: 'ready' });
		expect(controller.connections).toHaveLength(1);
	});

	it('aborts on dispose and drops the result', async () => {
		const { controller, calls } = setup();
		controller.sync();
		controller.dispose();
		expect(calls[0]!.signal?.aborted).toBe(true);
		calls[0]!.resolve();
		await flush();
		expect(controller.connections).toEqual([]);
		controller.reload();
		expect(calls).toHaveLength(1);
		expect(sessionEnded.size).toBe(0);
	});

	it('aborts when the session ends and drops the result', async () => {
		const { controller, calls } = setup();
		controller.sync();
		for (const listener of sessionEnded) listener();
		expect(calls[0]!.signal?.aborted).toBe(true);
		calls[0]!.resolve();
		await flush();
		expect(controller.connections).toEqual([]);
		expect(controller.state).toEqual({ phase: 'loading' });
	});

	it('clears loaded data on session end and the next sync() loads again', async () => {
		const { controller, calls } = setup();
		controller.sync();
		calls[0]!.resolve();
		await flush();
		expect(controller.state).toEqual({ phase: 'ready' });
		expect(controller.connections).toHaveLength(1);
		for (const listener of sessionEnded) listener();
		expect(controller.state).toEqual({ phase: 'loading' });
		expect(controller.connections).toEqual([]);
		expect(controller.profiles).toEqual([]);
		controller.sync();
		expect(calls).toHaveLength(2);
	});

	it('reloads on an organization switch, not on the same organization', async () => {
		const { controller, calls, state } = setup();
		controller.sync();
		controller.sync();
		expect(calls).toHaveLength(1);
		calls[0]!.resolve();
		await flush();
		state.org = 'org-2';
		controller.sync();
		expect(calls).toHaveLength(2);
		expect(calls[1]!.org).toBe('org-2');
		expect(controller.connections).toEqual([]);
	});

	it('reload() after the wizard reads again for the same organization and resolves when ready', async () => {
		const { controller, calls } = setup();
		controller.sync();
		calls[0]!.resolve();
		await flush();
		const pending = controller.reload();
		expect(calls).toHaveLength(2);
		expect(controller.state).toEqual({ phase: 'loading' });
		expect(controller.connections).toHaveLength(1);
		calls[1]!.resolve();
		await pending;
		expect(controller.state).toEqual({ phase: 'ready' });
	});

	it('shows an error state with the structured code', async () => {
		const { controller, calls } = setup();
		controller.sync();
		calls[0]!.reject({ source: 'api', code: 'not_authorized', message: 'No.' });
		await flush();
		expect(controller.state).toEqual({ phase: 'error', code: 'not_authorized', message: 'No.' });
	});

	it('keeps the failure on the loading state while a retry reloads, and drops it once ready', async () => {
		const { controller, calls } = setup();
		controller.sync();
		calls[0]!.reject({ source: 'api', code: 'not_authorized', message: 'No.' });
		await flush();
		controller.reload();
		expect(controller.state).toEqual({
			phase: 'loading',
			failure: { code: 'not_authorized', message: 'No.' }
		});
		calls[1]!.resolve();
		await flush();
		expect(controller.state).toEqual({ phase: 'ready' });
		controller.reload();
		expect(controller.state).toEqual({ phase: 'loading' });
	});

	it('a failed read through the real readers is an error with the code, not ready and empty', async () => {
		const readers = createSetupReaders({
			read: () => Promise.resolve({ status: 403, body: { error: { code: 'not_authorized' } } })
		});
		const controller = new AgentSetupController({ organizationId: () => 'org-1', readers });
		controller.sync();
		await flush();
		expect(controller.state).toMatchObject({ phase: 'error', code: 'not_authorized' });
		expect(controller.connections).toEqual([]);
	});

	it('loads detected CLI runtimes independently without blocking model profiles', async () => {
		const { controller, calls, cliCalls } = setup();
		controller.sync();
		controller.syncCliRuntimes();
		expect(controller.cliRuntimesState).toEqual({ phase: 'loading' });

		calls[0]!.resolve();
		cliCalls[0]!.reject({ source: 'api', code: 'unavailable', message: 'Office offline.' });
		await flush();

		expect(controller.state).toEqual({ phase: 'ready' });
		expect(controller.profiles).toHaveLength(1);
		expect(controller.cliRuntimesState).toEqual({
			phase: 'error',
			code: 'unavailable',
			message: 'Office offline.'
		});
		expect(controller.cliRuntimes).toEqual({ officeId: '', runtimes: [] });

		controller.reloadCliRuntimes();
		expect(controller.cliRuntimesState).toEqual({
			phase: 'loading',
			failure: { code: 'unavailable', message: 'Office offline.' }
		});
		cliCalls[1]!.resolve();
		await flush();
		expect(controller.cliRuntimesState).toEqual({ phase: 'ready' });
		expect(controller.cliRuntimes).toEqual(cliResult);
	});

	it('aborts superseded CLI runtime loads, ignores stale late results, and cleans up on dispose and session end', async () => {
		const { controller, cliCalls, state } = setup();
		controller.syncCliRuntimes();
		controller.syncCliRuntimes();
		expect(cliCalls).toHaveLength(1);

		controller.reloadCliRuntimes();
		expect(cliCalls[0]!.signal?.aborted).toBe(true);
		expect(cliCalls[1]!.signal?.aborted).toBe(false);
		cliCalls[0]!.resolve();
		await flush();
		expect(controller.cliRuntimesState).toEqual({ phase: 'loading' });
		expect(controller.cliRuntimes.runtimes).toEqual([]);

		cliCalls[1]!.resolve();
		await flush();
		expect(controller.cliRuntimesState).toEqual({ phase: 'ready' });
		expect(controller.cliRuntimes.runtimes).toHaveLength(2);

		// Session end drops CLI runtime data and allows next syncCliRuntimes() to reload.
		for (const listener of sessionEnded) listener();
		expect(controller.cliRuntimesState).toEqual({ phase: 'loading' });
		expect(controller.cliRuntimes).toEqual({ officeId: '', runtimes: [] });

		controller.syncCliRuntimes();
		expect(cliCalls).toHaveLength(3);
		state.org = 'org-2';
		controller.syncCliRuntimes();
		expect(cliCalls[2]!.signal?.aborted).toBe(true);
		expect(cliCalls[3]!.org).toBe('org-2');

		controller.dispose();
		expect(cliCalls[3]!.signal?.aborted).toBe(true);
		cliCalls[3]!.resolve();
		await flush();
		expect(controller.cliRuntimes.runtimes).toEqual([]);
	});

	it('toggles includeArchived, reloads with includeArchived option, aborts in-flight read, and resets on session end', async () => {
		const { controller, calls } = setup();
		expect(controller.includeArchived).toBe(false);
		controller.sync();
		expect(calls[0]!.includeArchived).toBe(false);

		controller.setIncludeArchived(true);
		expect(controller.includeArchived).toBe(true);
		expect(calls[0]!.signal?.aborted).toBe(true);
		expect(calls[1]!.includeArchived).toBe(true);
		calls[1]!.resolve();
		await flush();
		expect(controller.state).toEqual({ phase: 'ready' });

		// No-op when set to same value.
		controller.setIncludeArchived(true);
		expect(calls).toHaveLength(2);

		// Session end resets includeArchived back to false.
		for (const listener of sessionEnded) listener();
		expect(controller.includeArchived).toBe(false);
	});
});
