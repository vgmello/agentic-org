import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { AgentSetupState } from '../../agent-setup.svelte';
import type { ConnectionDisplay } from '../../connections-present';
import ConnectionsView from './ConnectionsView.svelte';

const connection = (over: Partial<ConnectionDisplay> = {}): ConnectionDisplay => ({
	id: 'c1',
	revision: 1,
	slug: 'team-claude',
	displayName: 'Team Claude',
	provider: 'claude',
	providerType: 'anthropic',
	authMode: 'subscription_cli',
	enabled: true,
	archived: false,
	maxConcurrentTurns: 4,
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
	mayCreate: boolean,
	extra: { includeArchived?: boolean; withActions?: boolean } = {}
): string {
	return render(ConnectionsView, {
		props: {
			state,
			connections,
			mayCreate,
			includeArchived: extra.includeArchived ?? false,
			onadd: () => {},
			onretry: () => {},
			...(extra.withActions ? { onselect: () => {}, ontogglearchived: () => {} } : {})
		}
	}).body;
}

describe('ConnectionsView', () => {
	it('shows each connection with provider, slug, models, offices ready and readiness', () => {
		const body = html({ phase: 'ready' }, [connection()], true, { withActions: true });
		expect(body).toContain('Team Claude');
		expect(body).toContain('team-claude');
		expect(body).toContain('Claude Code');
		expect(body).toContain('2 models');
		expect(body).toContain('1 of 2 offices ready');
		expect(body).toContain('data-readiness="ready"');
		expect(body).toContain('Ready');
		expect(body).toContain('Show archived');
		expect(body).toContain('aria-label="Edit Team Claude"');
	});

	it('shows View action for plain members and Disabled/Archived pills clearly', () => {
		const body = html(
			{ phase: 'ready' },
			[
				connection({ id: 'c-dis', displayName: 'Paused Claude', enabled: false }),
				connection({ id: 'c-arch', displayName: 'Old Codex', enabled: false, archived: true })
			],
			false,
			{ includeArchived: true, withActions: true }
		);
		expect(body).not.toContain('Add connection');
		expect(body).toContain('aria-label="View Paused Claude"');
		expect(body).toContain('data-connection-state="disabled"');
		expect(body).toContain('data-connection-state="archived"');
		expect(body).toContain('data-archived="true"');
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
