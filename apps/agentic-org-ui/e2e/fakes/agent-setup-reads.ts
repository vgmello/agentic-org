import type { Page } from '@playwright/test';

// The three org-scoped reads Agent setup's Connections and Runtimes pages make (setup-readers.ts), in the wire shape.
const READS: Record<string, unknown> = {
	'provider-connections': {
		connections: [
			{ id: 'conn-claude', name: 'Claude (team)', runtime_driver: 'claude_code' },
			{ id: 'conn-codex', name: 'Codex', runtime_driver: 'codex' }
		]
	},
	'provider-connections/bindings': {
		bindings: [
			{
				binding: { office_id: 'office-hq', connection_id: 'conn-claude' },
				state: { status: 'ready' },
				models: [{ model_id: 'sonnet' }]
			}
		]
	},
	'model-profiles': {
		profiles: [
			{ id: 'profile-std', name: 'Standard', connection_ids: ['conn-claude', 'conn-codex'] }
		]
	}
};

export async function serveAgentSetupReads(page: Page) {
	await page.route(
		/\/api\/v1\/organizations\/[^/]+\/(provider-connections(?:\/bindings)?|model-profiles)(\?.*)?$/,
		(route) => {
			const key = new URL(route.request().url()).pathname.split('/').slice(5).join('/');
			return route.fulfill({ status: 200, json: { result: READS[key] } });
		}
	);
}
