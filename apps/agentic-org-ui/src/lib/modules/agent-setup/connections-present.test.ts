import { describe, expect, it } from 'vitest';
import { presentConnection } from './connections-present';
import type { WireConnection } from './http-wire';
import type { WireBinding } from './setup-readers';

const conn: WireConnection = {
	id: 'conn-1',
	revision: 2,
	key: 'claude-main',
	name: 'Claude Code',
	providerType: 'anthropic',
	authMode: 'subscription_cli',
	subscriptionIdentity: 'team@acme.test',
	runtimeDriver: 'claude',
	endpointUrl: 'https://api.anthropic.com',
	enabled: true,
	archived: false,
	maxConcurrentTurns: 6
};

describe('presentConnection', () => {
	it('shows provider, name, slug, metadata, per-office status and distinct discovered models', () => {
		const bindings: WireBinding[] = [
			{
				officeId: 'off-1',
				connectionId: 'conn-1',
				status: 'ready',
				stale: false,
				modelIds: ['a', 'b']
			},
			{ officeId: 'off-2', connectionId: 'conn-1', modelIds: ['b', 'c'] },
			{ officeId: 'off-1', connectionId: 'other', status: 'ready', modelIds: ['z'] }
		];
		expect(presentConnection(conn, bindings)).toEqual({
			id: 'conn-1',
			revision: 2,
			slug: 'claude-main',
			provider: 'claude',
			providerType: 'anthropic',
			authMode: 'subscription_cli',
			subscriptionIdentity: 'team@acme.test',
			displayName: 'Claude Code',
			endpointUrl: 'https://api.anthropic.com',
			enabled: true,
			archived: false,
			maxConcurrentTurns: 6,
			offices: [
				{ officeId: 'off-1', status: 'ready', stale: false, modelCount: 2 },
				{ officeId: 'off-2', modelCount: 2 }
			],
			discoveredModelCount: 3
		});
	});

	it('has no offices and no models when nothing is bound', () => {
		const out = presentConnection(conn, []);
		expect(out.offices).toEqual([]);
		expect(out.discoveredModelCount).toBe(0);
	});
});
