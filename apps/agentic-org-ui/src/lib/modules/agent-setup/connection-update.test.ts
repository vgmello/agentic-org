import { describe, expect, it, vi } from 'vitest';
import {
	buildUpdateConnectionPayload,
	isValidEndpointUrl,
	isValidLine,
	updateProviderConnection
} from './connection-update';

describe('connection-update validators and payload builder', () => {
	it('builds exact ProviderConnectionUpdateParams payload and never sends endpoint_url with clear_endpoint_url', () => {
		expect(
			buildUpdateConnectionPayload(
				{
					connectionId: 'conn-1',
					expectedVersion: 3,
					name: 'Team Claude',
					endpointUrl: 'https://api.anthropic.com',
					enabled: false,
					maxConcurrentTurns: 6
				},
				'cmd-1'
			)
		).toEqual({
			command_id: 'cmd-1',
			connection_id: 'conn-1',
			expected_version: 3,
			name: 'Team Claude',
			endpoint_url: 'https://api.anthropic.com',
			enabled: false,
			max_concurrent_turns: 6
		});

		const cleared = buildUpdateConnectionPayload(
			{
				connectionId: 'conn-1',
				expectedVersion: 4,
				endpointUrl: 'https://ignored.example',
				clearEndpointUrl: true
			},
			'cmd-2'
		);
		expect(cleared).toEqual({
			command_id: 'cmd-2',
			connection_id: 'conn-1',
			expected_version: 4,
			clear_endpoint_url: true
		});
		expect(cleared).not.toHaveProperty('endpoint_url');
	});

	it('validates endpoint URLs matching server rules (https or loopback http, no credentials/whitespace)', () => {
		expect(isValidEndpointUrl('https://api.openai.com/v1')).toBe(true);
		expect(isValidEndpointUrl('http://localhost:8080/v1')).toBe(true);
		expect(isValidEndpointUrl('http://127.0.0.1:4000')).toBe(true);
		expect(isValidEndpointUrl('http://[::1]:8080/api')).toBe(true);

		expect(isValidEndpointUrl('http://api.openai.com/v1')).toBe(false);
		expect(isValidEndpointUrl('https://user:pass@api.openai.com/v1')).toBe(false);
		expect(isValidEndpointUrl('https://api.openai.com/v1 with space')).toBe(false);
		expect(isValidEndpointUrl('https://api.openai.com\\v1')).toBe(false);
		expect(isValidEndpointUrl('https://api.openai.com:0')).toBe(false);
		expect(isValidEndpointUrl('ftp://api.openai.com')).toBe(false);
		expect(isValidEndpointUrl(`https://api.openai.com/${'a'.repeat(180)}`)).toBe(false);
	});

	it('validates single-line names matching records::is_line', () => {
		expect(isValidLine('Team Claude')).toBe(true);
		expect(isValidLine('')).toBe(false);
		expect(isValidLine('line1\nline2')).toBe(false);
		expect(isValidLine('zero\u200bwidth')).toBe(false);
		expect(isValidLine('a'.repeat(201))).toBe(false);
	});
});

describe('updateProviderConnection', () => {
	it('posts to /provider-connections/update with encoded org id, signal, and decodes EntityOpResult', async () => {
		const ctrl = new AbortController();
		const submit = vi.fn(async () => ({
			status: 200,
			body: { result: { id: 'conn-1', revision: 4, generation: 9 } }
		}));
		const out = await updateProviderConnection(
			'org 1',
			{ connectionId: 'conn-1', expectedVersion: 3, archived: true },
			ctrl.signal,
			{ submit, newId: () => 'cmd-auto' }
		);
		expect(out).toEqual({ ok: true, result: { id: 'conn-1', revision: 4, generation: 9 } });
		expect(submit).toHaveBeenCalledWith(
			'/api/v1/organizations/org%201/provider-connections/update',
			{
				command_id: 'cmd-auto',
				connection_id: 'conn-1',
				expected_version: 3,
				archived: true
			},
			ctrl.signal
		);
	});

	it('classifies 409 conflict, 400 field error (definite), and 503/429 (unconfirmed retryable)', async () => {
		const conflict = await updateProviderConnection(
			'org-1',
			{ commandId: 'cmd-1', connectionId: 'conn-1', expectedVersion: 1, name: 'X' },
			undefined,
			{
				submit: async () => ({
					status: 409,
					body: { error: { code: 'conflict', message: 'stale revision' } }
				})
			}
		);
		expect(conflict).toEqual({
			ok: false,
			status: 409,
			definite: true,
			conflict: true,
			code: 'conflict',
			message: 'stale revision'
		});

		const fieldErr = await updateProviderConnection(
			'org-1',
			{ commandId: 'cmd-2', connectionId: 'conn-1', expectedVersion: 1, name: 'Bad' },
			undefined,
			{
				submit: async () => ({
					status: 400,
					body: { error: { code: 'invalid_name', field: 'name', message: 'Name refused.' } }
				})
			}
		);
		expect(fieldErr).toEqual({
			ok: false,
			status: 400,
			definite: true,
			conflict: false,
			code: 'invalid_name',
			field: 'name',
			message: 'Name refused.'
		});

		const retryable = await updateProviderConnection(
			'org-1',
			{ commandId: 'cmd-3', connectionId: 'conn-1', expectedVersion: 1, enabled: false },
			undefined,
			{
				submit: async () => ({
					status: 503,
					body: { error: { code: 'unavailable', message: 'Office offline.' } }
				})
			}
		);
		expect(retryable).toMatchObject({
			ok: false,
			status: 503,
			definite: false,
			conflict: false
		});
	});
});
