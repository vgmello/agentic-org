import { describe, expect, it } from 'vitest';
import { presentConnection } from './connections-present';
import type { WireBinding } from './setup-readers';

const conn = { id: 'conn-1', name: 'Claude Code', runtimeDriver: 'claude', enabled: true };

describe('presentConnection', () => {
	it('shows provider, name, per-office status and distinct discovered models', () => {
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
			provider: 'claude',
			displayName: 'Claude Code',
			enabled: true,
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
