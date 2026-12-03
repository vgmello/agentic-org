import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { AgentSetupState } from '../../agent-setup.svelte';
import type { ConnectionDisplay } from '../../connections-present';
import ConnectionsView from './ConnectionsView.svelte';

const connection = (over: Partial<ConnectionDisplay> = {}): ConnectionDisplay => ({
	id: 'c1',
	displayName: 'Team Claude',
	provider: 'claude',
	enabled: true,
	offices: [
		{ officeId: 'o1', status: 'ready', modelCount: 2 },
		{ officeId: 'o2', status: 'auth_expired', modelCount: 0 }
	],
	discoveredModelCount: 2,
	...over
});

function html(
	state: AgentSetupState,
	connections: ConnectionDisplay[],
	mayCreate: boolean
): string {
	return render(ConnectionsView, {
		props: { state, connections, mayCreate, onadd: () => {}, onretry: () => {} }
	}).body;
}

describe('ConnectionsView', () => {
	it('shows each connection with provider, models, offices ready and readiness', () => {
		const body = html({ phase: 'ready' }, [connection()], true);
		expect(body).toContain('Team Claude');
		expect(body).toContain('Claude Code');
		expect(body).toContain('2 models');
		expect(body).toContain('1 of 2 offices ready');
		expect(body).toContain('data-readiness="ready"');
		expect(body).toContain('Ready');
	});

	it('says an unreported readiness is not reported, not ready', () => {
		const body = html({ phase: 'ready' }, [connection({ offices: [] })], false);
		expect(body).toContain('Not reported');
		expect(body).toContain('Not bound to an office');
	});

	it('shows the empty state, with Add only to a creator', () => {
		const owner = html({ phase: 'ready' }, [], true);
		expect(owner).toContain('No provider connections yet');
		// One Add button, in the header: it survives the reload skeleton, so the dialog's focus return keeps an opener.
		expect(owner.match(/<button/g)).toHaveLength(1);
		const other = html({ phase: 'ready' }, [], false);
		expect(other).toContain('No provider connections yet');
		expect(other).not.toContain('Add connection');
	});

	it('hides Add from a non-creator on a populated list', () => {
		expect(html({ phase: 'ready' }, [connection()], false)).not.toContain('Add connection');
		expect(html({ phase: 'ready' }, [connection()], true)).toContain('Add connection');
	});

	it('shows loading as a skeleton and an error with its code and Retry', () => {
		expect(html({ phase: 'loading' }, [], true)).toContain('provider connections');
		const body = html({ phase: 'error', code: 'unavailable', message: 'Office is down' }, [], true);
		expect(body).toContain("Couldn't load provider connections");
		expect(body).toContain('Office is down');
		expect(body).toContain('code: unavailable');
		expect(body).toContain('Retry');
	});

	it('keeps the error and Retry mounted, marked retrying, while a retry reloads', () => {
		const body = html(
			{ phase: 'loading', failure: { code: 'unavailable', message: 'Office is down' } },
			[],
			true
		);
		expect(body).toContain("Couldn't load provider connections");
		expect(body).toContain('code: unavailable');
		expect(body).toContain('Retrying…');
	});
});
