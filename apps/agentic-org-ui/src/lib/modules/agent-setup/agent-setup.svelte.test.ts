import { beforeEach, describe, expect, it, vi } from 'vitest';
import { AgentSetupController } from './agent-setup.svelte';
import type { WireConnection, WireProfile } from './http-wire';
import { createSetupReaders, type SetupReaders, type WireBinding } from './setup-readers';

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
	name: 'Claude Code',
	runtimeDriver: 'claude',
	enabled: true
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

interface Call {
	org: string;
	signal: AbortSignal | undefined;
	resolve(): void;
	reject(e: unknown): void;
}

/** Readers whose three calls of one load settle together, when the test says so. */
function setup(org = 'org-1') {
	const state = { org };
	const calls: Call[] = [];
	const readers: SetupReaders = {
		readConnections: (o, signal) =>
			new Promise((resolve, reject) => {
				calls.push({ org: o, signal, resolve: () => resolve([conn]), reject });
			}),
		readProfiles: () => Promise.resolve([profile]),
		readBindings: () => Promise.resolve([binding])
	};
	const controller = new AgentSetupController({ organizationId: () => state.org, readers });
	return { controller, calls, state };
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
				provider: 'claude',
				displayName: 'Claude Code',
				enabled: true,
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

	it('reload() after the wizard reads again for the same organization', async () => {
		const { controller, calls } = setup();
		controller.sync();
		calls[0]!.resolve();
		await flush();
		controller.reload();
		expect(calls).toHaveLength(2);
		expect(controller.state).toEqual({ phase: 'loading' });
		expect(controller.connections).toHaveLength(1);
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
});
