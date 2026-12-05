import { describe, expect, it, vi } from 'vitest';
import { createSetupReaders } from './setup-readers';

const ORG = '/api/v1/organizations/org-1';

function readers(body: unknown, status = 200) {
	const read = vi.fn(async (...args: [string, AbortSignal?]) => ({ status, body, args }));
	return { read, ...createSetupReaders({ read }) };
}

const bindingRow = {
	binding: { office_id: 'off-1', connection_id: 'conn-1', revision: 2 },
	state: { status: 'ready', stale: false },
	models: [{ model_id: 'sonnet' }, { model_id: 'opus' }]
};

describe('setup readers', () => {
	it('reads connections with full ProviderConnectionView fields, deduplicates ids, and supports include_archived', async () => {
		const ctrl = new AbortController();
		const r = readers({
			result: {
				connections: [
					{
						id: 'conn-1',
						revision: 3,
						key: 'claude-team',
						name: 'Claude',
						provider_type: 'anthropic',
						auth_mode: 'subscription_cli',
						subscription_identity: 'team@acme.test',
						runtime_driver: 'claude',
						endpoint_url: 'https://api.anthropic.com',
						enabled: true,
						archived: false,
						max_concurrent_turns: 8,
						created_at: '2026-12-01T00:00:00Z',
						updated_at: '2026-12-02T00:00:00Z'
					},
					{ id: 'conn-1', name: 'Duplicate', runtime_driver: 'claude' },
					{ name: 'x' }
				]
			}
		});
		const out = await r.readConnections('org-1');
		expect(out).toEqual([
			{
				id: 'conn-1',
				revision: 3,
				key: 'claude-team',
				name: 'Claude',
				providerType: 'anthropic',
				authMode: 'subscription_cli',
				subscriptionIdentity: 'team@acme.test',
				runtimeDriver: 'claude',
				endpointUrl: 'https://api.anthropic.com',
				enabled: true,
				archived: false,
				maxConcurrentTurns: 8,
				createdAt: '2026-12-01T00:00:00Z',
				updatedAt: '2026-12-02T00:00:00Z'
			}
		]);
		expect(r.read.mock.calls[0][0]).toBe(`${ORG}/provider-connections`);

		await r.readConnections('org-1', { includeArchived: true, signal: ctrl.signal });
		expect(r.read.mock.calls[1][0]).toBe(`${ORG}/provider-connections?include_archived=true`);
		expect(r.read.mock.calls[1][1]).toBe(ctrl.signal);
	});

	it('reads profiles and rejects with the structured code on a refusal', async () => {
		expect(
			await readers({
				result: { profiles: [{ id: 'p1', name: 'P', connection_ids: ['conn-1'] }, 7] }
			}).readProfiles('org-1')
		).toEqual([{ id: 'p1', name: 'P', connectionIds: ['conn-1'], archived: false }]);
		await expect(
			readers({ error: { code: 'not_authorized', message: 'No.' } }, 403).readProfiles('org-1')
		).rejects.toMatchObject({ source: 'api', code: 'not_authorized' });
		await expect(readers({}, 500).readConnections('org-1')).rejects.toMatchObject({
			code: 'unavailable'
		});
		await expect(readers({}, 500).readBindings('org-1')).rejects.toMatchObject({
			code: 'unavailable'
		});
	});

	it('reads bindings with office state and discovered models', async () => {
		const r = readers({ result: { bindings: [bindingRow] } });
		expect(await r.readBindings('org-1')).toEqual([
			{
				officeId: 'off-1',
				connectionId: 'conn-1',
				status: 'ready',
				stale: false,
				modelIds: ['sonnet', 'opus']
			}
		]);
		expect(r.read.mock.calls[0][0]).toBe(`${ORG}/provider-connections/bindings`);
	});

	it('drops a malformed binding row and keeps the rest', async () => {
		const out = await readers({
			result: { bindings: [{ binding: { office_id: 'off-1' }, models: [] }, 'junk', bindingRow] }
		}).readBindings('org-1');
		expect(out.map((b) => b.connectionId)).toEqual(['conn-1']);
	});

	it('never forwards a status outside the four server values', async () => {
		const row = { ...bindingRow, state: { status: 'degraded', stale: false } };
		const [b] = await readers({ result: { bindings: [row] } }).readBindings('org-1');
		expect(b).not.toHaveProperty('status');
	});

	it('counts only usable models: not denied, not stale', async () => {
		const row = {
			...bindingRow,
			models: [
				{ model_id: 'ok', entitlement: 'confirmed', stale: false },
				{ model_id: 'unk', entitlement: 'unknown' },
				{ model_id: 'no', entitlement: 'denied', stale: false },
				{ model_id: 'old', entitlement: 'confirmed', stale: true }
			]
		};
		const [b] = await readers({ result: { bindings: [row] } }).readBindings('org-1');
		expect(b?.modelIds).toEqual(['ok', 'unk']);
	});

	it('passes the abort signal down and rejects once aborted', async () => {
		const ctrl = new AbortController();
		const read = vi.fn(async (_path: string, signal?: AbortSignal) => {
			if (signal?.aborted) throw new DOMException('aborted', 'AbortError');
			return { status: 200, body: { result: { bindings: [bindingRow] } } };
		});
		const { readBindings } = createSetupReaders({ read });
		ctrl.abort();
		await expect(readBindings('org-1', ctrl.signal)).rejects.toThrow('aborted');
		expect(read.mock.calls[0][1]).toBe(ctrl.signal);
	});

	it('reads detected CLI runtimes, drops malformed/duplicate rows, and preserves optional binaryPath', async () => {
		const r = readers({
			result: {
				office_id: 'off-hq',
				runtimes: [
					{
						runtime_id: 'claude',
						display_name: 'Claude Code',
						binary_name: 'claude',
						protocol: 'stream_json',
						provider_type: 'anthropic',
						installed: true,
						binary_path: '/usr/local/bin/claude'
					},
					{
						runtime_id: 'claude',
						display_name: 'Duplicate Claude',
						binary_name: 'claude',
						protocol: 'stream_json',
						provider_type: 'anthropic',
						installed: false
					},
					{
						runtime_id: 'gemini',
						display_name: 'Gemini CLI',
						binary_name: 'gemini',
						protocol: 'acp',
						provider_type: 'google',
						installed: false
					},
					{ runtime_id: 'bad', display_name: 'Missing installed', binary_name: 'bad' },
					'junk'
				]
			}
		});
		const out = await r.readCliRuntimes('org-1');
		expect(r.read.mock.calls[0][0]).toBe(`${ORG}/cli-runtimes`);
		expect(out).toEqual({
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
		});
		expect(out.runtimes[1]).not.toHaveProperty('binaryPath');
	});

	it('encodes optional office_id and installed query params and forwards AbortSignal for CLI runtimes', async () => {
		const ctrl = new AbortController();
		const r = readers({ result: { office_id: 'off-2', runtimes: [] } });
		await r.readCliRuntimes('org-1', {
			officeId: 'off-2',
			installed: true,
			signal: ctrl.signal
		});
		expect(r.read.mock.calls[0][0]).toBe(`${ORG}/cli-runtimes?office_id=off-2&installed=true`);
		expect(r.read.mock.calls[0][1]).toBe(ctrl.signal);

		await r.readCliRuntimes('org-1', { officeId: '   ', installed: false });
		expect(r.read.mock.calls[1][0]).toBe(`${ORG}/cli-runtimes?installed=false`);

		await expect(
			readers({ error: { code: 'not_found', message: 'Unknown office.' } }, 404).readCliRuntimes(
				'org-1',
				{ officeId: 'off-foreign' }
			)
		).rejects.toMatchObject({ source: 'api', code: 'not_found' });
	});
});
