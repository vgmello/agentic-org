import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { GatewayReply } from '$lib/platform/http/gateway-errors';
import { ConnectionEditor } from './connection-editor.svelte';
import type { ConnectionDisplay } from './connections-present';

const sessionEnded = vi.hoisted(() => new Set<() => void>());
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		onSessionEnded: (listener: () => void) => {
			sessionEnded.add(listener);
			return () => sessionEnded.delete(listener);
		},
		controller: () => ({ submit: () => Promise.reject(new Error('unused')) })
	}
}));

beforeEach(() => sessionEnded.clear());

const sampleConnection = (over: Partial<ConnectionDisplay> = {}): ConnectionDisplay => ({
	id: 'conn-1',
	revision: 3,
	slug: 'claude-team',
	provider: 'claude',
	providerType: 'anthropic',
	authMode: 'subscription_cli',
	subscriptionIdentity: 'team@acme.test',
	displayName: 'Claude (team)',
	endpointUrl: 'https://api.anthropic.com',
	enabled: true,
	archived: false,
	maxConcurrentTurns: 4,
	offices: [{ officeId: 'off-1', status: 'ready', modelCount: 2 }],
	discoveredModelCount: 2,
	...over
});

interface Call {
	path: string;
	body: Record<string, unknown>;
	signal: AbortSignal | undefined;
}

function makeEditor(
	connection: ConnectionDisplay,
	responder: (call: Call, index: number) => Promise<GatewayReply>
) {
	const calls: Call[] = [];
	let idSeq = 0;
	const editor = new ConnectionEditor(() => 'org-1', connection, {
		newId: () => `cmd-${++idSeq}`,
		submit: (path, body, signal) => {
			const call: Call = { path, body: body as Record<string, unknown>, signal };
			calls.push(call);
			return responder(call, calls.length - 1);
		}
	});
	return { editor, calls };
}

describe('ConnectionEditor', () => {
	it('sends only changed fields with expected_version and clear_endpoint_url when clearing an endpoint', async () => {
		const { editor, calls } = makeEditor(sampleConnection(), async () => ({
			status: 200,
			body: { result: { id: 'conn-1', revision: 4, generation: 2 } }
		}));
		editor.name = '  Claude Prod  ';
		editor.endpointUrl = '   ';
		editor.maxConcurrentTurns = '8';
		editor.enabled = false;

		expect(await editor.save()).toBe(true);
		expect(editor.status).toBe('saved');
		expect(editor.commandId).toBeUndefined();
		expect(calls).toHaveLength(1);
		expect(calls[0]!.path).toBe('/api/v1/organizations/org-1/provider-connections/update');
		expect(calls[0]!.body).toEqual({
			command_id: 'cmd-1',
			connection_id: 'conn-1',
			expected_version: 3,
			name: 'Claude Prod',
			clear_endpoint_url: true,
			max_concurrent_turns: 8,
			enabled: false
		});
		expect(calls[0]!.body).not.toHaveProperty('endpoint_url');
	});

	it('validates display name, endpoint URL, and max concurrent turns before submitting', async () => {
		const { editor, calls } = makeEditor(sampleConnection(), async () => ({
			status: 200,
			body: { result: { id: 'conn-1', revision: 4, generation: 2 } }
		}));
		editor.name = '   ';
		editor.endpointUrl = 'http://not-loopback.example/v1';
		editor.maxConcurrentTurns = '0';

		expect(await editor.save()).toBe(false);
		expect(calls).toHaveLength(0);
		expect(editor.fieldErrors.name).toBeTruthy();
		expect(editor.fieldErrors.endpointUrl).toBeTruthy();
		expect(editor.fieldErrors.maxConcurrentTurns).toBeTruthy();
	});

	it('preserves idempotency key on 5xx and network retry, and resets it on definite 4xx refusal', async () => {
		const responses: Array<() => Promise<GatewayReply>> = [
			async () => ({ status: 503, body: { error: { code: 'unavailable', message: 'Offline.' } } }),
			async () => Promise.reject(new Error('network down')),
			async () => ({
				status: 400,
				body: { error: { code: 'invalid_name', field: 'name', message: 'Bad name.' } }
			}),
			async () => ({ status: 200, body: { result: { id: 'conn-1', revision: 4, generation: 2 } } })
		];
		const { editor, calls } = makeEditor(sampleConnection(), (_call, idx) => responses[idx]!());
		editor.name = 'Claude Renamed';

		// 1. 503 -> unconfirmed, keeps cmd-1
		expect(await editor.save()).toBe(false);
		expect(editor.commandId).toBe('cmd-1');
		expect(editor.formError).toBe('Offline.');

		// 2. Network throw -> unconfirmed, keeps cmd-1
		expect(await editor.save()).toBe(false);
		expect(editor.commandId).toBe('cmd-1');
		expect(calls[1]!.body.command_id).toBe('cmd-1');

		// 3. Definite 400 field error -> clears cmd-1 and sets inline fieldError
		expect(await editor.save()).toBe(false);
		expect(calls[2]!.body.command_id).toBe('cmd-1');
		expect(editor.commandId).toBeUndefined();
		expect(editor.fieldErrors.name).toBe('Bad name.');

		// 4. Corrected resubmit -> mints fresh cmd-2
		editor.name = 'Claude Valid';
		expect(await editor.save()).toBe(true);
		expect(calls[3]!.body.command_id).toBe('cmd-2');
		expect(editor.commandId).toBeUndefined();
	});

	it('handles 409 stale-revision conflict with conflict flag and actionable error', async () => {
		const { editor } = makeEditor(sampleConnection(), async () => ({
			status: 409,
			body: { error: { code: 'conflict', message: 'stale revision' } }
		}));
		editor.requestArchive();
		expect(editor.confirmingArchive).toBe(true);

		expect(await editor.archive()).toBe(false);
		expect(editor.conflict).toBe(true);
		expect(editor.confirmingArchive).toBe(false);
		expect(editor.formError).toBe('stale revision');
		expect(editor.commandId).toBeUndefined();
	});

	it('archives and restores with expected_version', async () => {
		const active = makeEditor(sampleConnection({ revision: 5 }), async () => ({
			status: 200,
			body: { result: { id: 'conn-1', revision: 6, generation: 3 } }
		}));
		expect(await active.editor.archive()).toBe(true);
		expect(active.calls[0]!.body).toEqual({
			command_id: 'cmd-1',
			connection_id: 'conn-1',
			expected_version: 5,
			archived: true
		});

		const archived = makeEditor(
			sampleConnection({ revision: 6, archived: true, enabled: false }),
			async () => ({
				status: 200,
				body: { result: { id: 'conn-1', revision: 7, generation: 4 } }
			})
		);
		expect(await archived.editor.restore()).toBe(true);
		expect(archived.calls[0]!.body).toEqual({
			command_id: 'cmd-1',
			connection_id: 'conn-1',
			expected_version: 6,
			archived: false
		});
	});

	it('aborts in-flight submit on dispose and session end and ignores late responses', async () => {
		let resolveFirst!: (reply: GatewayReply) => void;
		const { editor, calls } = makeEditor(
			sampleConnection(),
			() => new Promise<GatewayReply>((resolve) => (resolveFirst = resolve))
		);
		editor.name = 'Updated';
		const pending = editor.save();
		expect(editor.busy).toBe(true);
		expect(calls[0]!.signal?.aborted).toBe(false);

		// Session end aborts and clears idempotency key.
		for (const listener of sessionEnded) listener();
		expect(calls[0]!.signal?.aborted).toBe(true);
		expect(editor.busy).toBe(false);
		expect(editor.commandId).toBeUndefined();
		resolveFirst({ status: 200, body: { result: { id: 'conn-1', revision: 4, generation: 2 } } });
		expect(await pending).toBe(false);
		expect(editor.status).toBe('editing');

		// Dispose aborts and unsubscribes session listener.
		const pending2 = editor.save();
		expect(calls[1]!.signal?.aborted).toBe(false);
		editor.dispose();
		expect(calls[1]!.signal?.aborted).toBe(true);
		expect(sessionEnded.size).toBe(0);
		resolveFirst({ status: 200, body: { result: { id: 'conn-1', revision: 4, generation: 2 } } });
		expect(await pending2).toBe(false);
	});
});
