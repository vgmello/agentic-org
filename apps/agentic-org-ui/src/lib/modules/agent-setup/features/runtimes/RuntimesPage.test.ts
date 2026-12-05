import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { AgentSetupController, AgentSetupState } from '../../agent-setup.svelte';
import type { WireConnection } from '../../http-wire';
import type { WireBinding } from '../../setup-readers';
import type { CliRuntimesResult } from '../../types';
import { presentProfiles } from '../../profiles-present';
import RuntimesPage from './RuntimesPage.svelte';
import {
	STATUS_WORD,
	connectionStatus,
	installedCountText,
	protocolLabel,
	providerTypeLabel,
	readyCountText
} from './status';

const wireConn = (
	id: string,
	name: string,
	runtimeDriver: string,
	enabled: boolean
): WireConnection => ({
	id,
	revision: 1,
	key: id,
	name,
	providerType: '',
	authMode: 'subscription_cli',
	runtimeDriver,
	enabled,
	archived: false,
	maxConcurrentTurns: 1
});

const connections: WireConnection[] = [
	wireConn('a', 'Alpha', 'claude', true),
	wireConn('b', 'Beta', 'codex', false)
];
const bindings: WireBinding[] = [
	{ officeId: 'o', connectionId: 'a', status: 'ready', stale: false, modelIds: [] }
];

const detectedCliRuntimes: CliRuntimesResult = {
	officeId: 'off-hq',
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

function html(
	state: AgentSetupState,
	profiles: ReturnType<typeof presentProfiles>,
	cliRuntimesState: AgentSetupState = { phase: 'ready' },
	cliRuntimes: CliRuntimesResult = { officeId: 'off-hq', runtimes: [] }
) {
	const controller = {
		state,
		profiles,
		cliRuntimesState,
		cliRuntimes,
		sync() {},
		syncCliRuntimes() {},
		reload() {},
		reloadCliRuntimes() {}
	} as unknown as AgentSetupController;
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

	it('renders detected CLI runtimes with installed/not-installed pills, metadata, and binary path when present', () => {
		const body = html({ phase: 'ready' }, profiles, { phase: 'ready' }, detectedCliRuntimes);
		expect(body).toContain('Detected CLI runtimes');
		expect(body).toContain('1 of 2 runtimes installed');
		expect(body).toContain('data-cli-runtime="claude"');
		expect(body).toContain('data-installed="true"');
		expect(body).toContain('Claude Code');
		expect(body).toContain('claude');
		expect(body).toContain('Anthropic · Stream JSON');
		expect(body).toContain('/usr/local/bin/claude');
		expect(body).toContain('Installed');
		expect(body).toContain('data-cli-runtime="gemini"');
		expect(body).toContain('data-installed="false"');
		expect(body).toContain('Gemini CLI');
		expect(body).toContain('Google · ACP');
		expect(body).toContain('Not installed');
		expect(body.match(/data-binary-path/g)).toHaveLength(1);
	});

	it('shows CLI runtime loading, empty, and error states independently without blocking Model Profiles', () => {
		const loadingBody = html({ phase: 'ready' }, profiles, { phase: 'loading' });
		expect(loadingBody).toContain('Default');
		expect(loadingBody).toContain('Loading detected CLI runtimes');

		const emptyBody = html({ phase: 'ready' }, profiles, { phase: 'ready' });
		expect(emptyBody).toContain('Default');
		expect(emptyBody).toContain('No CLI runtimes reported');

		const errorBody = html({ phase: 'ready' }, profiles, {
			phase: 'error',
			code: 'unavailable',
			message: 'Office offline.'
		});
		expect(errorBody).toContain('Default');
		expect(errorBody).toContain('1 of 3 connections ready');
		expect(errorBody).toContain("Couldn't check detected CLI runtimes");
		expect(errorBody).toContain('Office offline. (code: unavailable)');
		expect(errorBody).toContain('Retry');

		const profileErrorBody = html(
			{ phase: 'error', code: 'not_authorized', message: 'No.' },
			[],
			{ phase: 'ready' },
			detectedCliRuntimes
		);
		expect(profileErrorBody).toContain('not_authorized');
		expect(profileErrorBody).toContain('Claude Code');
	});
});

describe('status', () => {
	it('says why a connection is not ready', () => {
		const rows = presentProfiles(
			[{ id: 'p', name: 'D', connectionIds: ['a', 'b', 'c', 'd'], archived: false }],
			['a', 'b', 'c', 'd'].map((id) => wireConn(id, id, 'x', true)),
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
		expect(installedCountText(1, 1)).toBe('1 of 1 runtime installed');
		expect(installedCountText(2, 6)).toBe('2 of 6 runtimes installed');
		expect(providerTypeLabel('anthropic')).toBe('Anthropic');
		expect(providerTypeLabel('custom_vendor')).toBe('custom_vendor');
		expect(protocolLabel('stream_json')).toBe('Stream JSON');
		expect(protocolLabel('app_server')).toBe('App Server');
		expect(protocolLabel('acp')).toBe('ACP');
		expect(protocolLabel('custom_proto')).toBe('custom_proto');
	});
});

function profiles0() {
	return presentProfiles(
		[{ id: 'p', name: 'D', connectionIds: ['b', 'gone', 'a'], archived: false }],
		connections,
		bindings
	);
}
