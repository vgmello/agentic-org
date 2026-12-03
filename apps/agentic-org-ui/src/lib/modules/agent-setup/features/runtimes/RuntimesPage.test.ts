import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { AgentSetupController, AgentSetupState } from '../../agent-setup.svelte';
import type { WireBinding } from '../../setup-readers';
import { presentProfiles } from '../../profiles-present';
import RuntimesPage from './RuntimesPage.svelte';
import { STATUS_WORD, connectionStatus, readyCountText } from './status';

const connections = [
	{ id: 'a', name: 'Alpha', runtimeDriver: 'claude', enabled: true },
	{ id: 'b', name: 'Beta', runtimeDriver: 'codex', enabled: false }
];
const bindings: WireBinding[] = [
	{ officeId: 'o', connectionId: 'a', status: 'ready', stale: false, modelIds: [] }
];

function html(state: AgentSetupState, profiles: ReturnType<typeof presentProfiles>) {
	const controller = { state, profiles, reload() {} } as unknown as AgentSetupController;
	return render(RuntimesPage, { props: { controller } }).body;
}

describe('RuntimesPage', () => {
	const profiles = presentProfiles(
		[{ id: 'p', name: 'Default', connectionIds: ['b', 'gone', 'a'], archived: false }],
		connections,
		bindings
	);

	it('keeps the server fallback order and flags the missing connection', () => {
		const body = html({ phase: 'ready' }, profiles);
		const order = [...body.matchAll(/data-connection="([^"]+)"/g)].map((m) => m[1]);
		expect(order).toEqual(['b', 'gone', 'a']);
		expect(body).toMatch(/data-connection="gone" data-status="missing"/);
		expect(body).toContain('Missing');
		expect(body).toContain('1 of 3 connections ready');
		expect(body).toContain('<ol role="list"');
		expect(body).not.toContain('Models');
	});

	it('shows the empty state', () => {
		const body = html({ phase: 'ready' }, []);
		expect(body).toContain('No model profiles yet');
		expect(body).not.toContain('data-profile');
	});

	it('shows the structured error code with Retry', () => {
		const body = html({ phase: 'error', code: 'unavailable', message: 'down' }, []);
		expect(body).toContain('unavailable');
		expect(body).toContain('Retry');
	});

	it('shows loading', () => {
		expect(html({ phase: 'loading' }, [])).toContain('Loading agent runtimes');
	});
});

describe('status', () => {
	it('says why a connection is not ready', () => {
		const rows = presentProfiles(
			[{ id: 'p', name: 'D', connectionIds: ['a', 'b', 'c', 'd'], archived: false }],
			['a', 'b', 'c', 'd'].map((id) => ({ id, name: id, runtimeDriver: 'x', enabled: true })),
			[
				{ officeId: 'o', connectionId: 'a', status: 'auth_expired', stale: false, modelIds: [] },
				{ officeId: 'o', connectionId: 'b', status: 'unavailable', stale: false, modelIds: [] },
				{ officeId: 'o', connectionId: 'c', status: 'ready', stale: true, modelIds: [] }
			]
		);
		expect(rows[0]!.connections.map((c) => STATUS_WORD[connectionStatus(c)])).toEqual([
			'Sign-in expired',
			'Unavailable',
			'Not reported',
			'Not reported'
		]);
	});

	it('maps each connection to a word', () => {
		const [p] = profiles0();
		expect(p!.connections.map(connectionStatus)).toEqual(['disabled', 'missing', 'ready']);
		expect(readyCountText(1, 1)).toBe('1 of 1 connection ready');
	});
});

function profiles0() {
	return presentProfiles(
		[{ id: 'p', name: 'D', connectionIds: ['b', 'gone', 'a'], archived: false }],
		connections,
		bindings
	);
}
