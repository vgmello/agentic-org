import { render } from 'svelte/server';
import { describe, expect, it, vi } from 'vitest';
import { ConnectionEditor } from '../../connection-editor.svelte';
import type { ConnectionDisplay } from '../../connections-present';
import EditConnectionForm from './EditConnectionForm.svelte';

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		onSessionEnded: () => () => {},
		controller: () => ({ submit: () => Promise.reject(new Error('unused')) })
	}
}));

const conn = (over: Partial<ConnectionDisplay> = {}): ConnectionDisplay => ({
	id: 'conn-1',
	revision: 2,
	slug: 'claude-team',
	provider: 'claude',
	providerType: 'anthropic',
	authMode: 'subscription_cli',
	subscriptionIdentity: 'team@lumen.dev',
	displayName: 'Claude (team)',
	endpointUrl: 'https://api.anthropic.com',
	enabled: true,
	archived: false,
	maxConcurrentTurns: 4,
	offices: [{ officeId: 'off-1', status: 'ready', modelCount: 2 }],
	discoveredModelCount: 2,
	...over
});

function renderDialog(
	connection: ConnectionDisplay,
	mayManage: boolean,
	mutate?: (e: ConnectionEditor) => void
) {
	const editor = new ConnectionEditor(() => 'org-1', connection);
	mutate?.(editor);
	const body = render(EditConnectionForm, {
		props: {
			editor,
			mayManage,
			onclose: () => {},
			onupdated: () => {},
			onreload: () => {}
		}
	}).body;
	editor.dispose();
	return body;
}

describe('EditConnectionDialog', () => {
	it('renders Connection slug (never bare Key), metadata, and owner edit/disable/archive controls', () => {
		const body = renderDialog(conn(), true);
		expect(body).toContain('Connection slug');
		expect(body).toContain('claude-team');
		expect(body).not.toMatch(/<dt[^>]*>\s*Key\s*<\/dt>/);
		expect(body).toContain('Claude Code');
		expect(body).toContain('Subscription CLI');
		expect(body).toContain('team@lumen.dev');
		expect(body).toContain('1 of 1 office ready');
		expect(body).toContain('Display name');
		expect(body).toContain('Endpoint URL (optional)');
		expect(body).toContain('Most turns at once');
		expect(body).toContain('Archive connection');
		expect(body).toContain('Save changes');
	});

	it('renders read-only details with zero edit, disable, or archive controls for plain members', () => {
		const body = renderDialog(conn(), false);
		expect(body).toContain('Connection slug');
		expect(body).toContain('claude-team');
		expect(body).toContain('team@lumen.dev');
		expect(body).toContain('Close');
		expect(body).not.toContain('Save changes');
		expect(body).not.toContain('Archive connection');
		expect(body).not.toContain('Restore connection');
		expect(body).not.toContain('<input');
	});

	it('renders inline archive confirmation, restore action for archived connections, and 409 reload recovery', () => {
		const confirming = renderDialog(conn(), true, (e) => e.requestArchive());
		expect(confirming).toContain('Confirm archive');
		expect(confirming).toContain('Keep connection');

		const archived = renderDialog(conn({ archived: true, enabled: false }), true);
		expect(archived).toContain('Restore connection');
		expect(archived).not.toContain('Archive connection');

		const conflicted = renderDialog(conn(), true, (e) => {
			e.conflict = true;
			e.formError = 'stale revision';
			e.fieldErrors = { enabled: 'Cannot enable an archived connection.' };
		});
		expect(conflicted).toContain('stale revision');
		expect(conflicted).toContain('Reload connections');
		expect(conflicted).toContain('Cannot enable an archived connection.');
	});
});
