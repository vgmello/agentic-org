import type { Page } from '@playwright/test';

// The org-scoped reads Agent setup's Connections and Runtimes pages make (setup-readers.ts), in the wire shape.
const READS: Record<string, unknown> = {
	'provider-connections': {
		connections: [
			{
				id: 'conn-claude',
				revision: 1,
				key: 'claude-team',
				name: 'Claude (team)',
				provider_type: 'anthropic',
				auth_mode: 'subscription_cli',
				subscription_identity: 'team@lumen.dev',
				runtime_driver: 'claude_code',
				enabled: true,
				archived: false,
				max_concurrent_turns: 4,
				created_at: '2026-11-19T00:00:00Z',
				updated_at: '2026-11-19T00:00:00Z'
			},
			{
				id: 'conn-codex',
				revision: 1,
				key: 'codex-main',
				name: 'Codex',
				provider_type: 'openai',
				auth_mode: 'subscription_cli',
				subscription_identity: 'codex@lumen.dev',
				runtime_driver: 'codex',
				endpoint_url: 'https://api.openai.com/v1',
				enabled: true,
				archived: false,
				max_concurrent_turns: 2,
				created_at: '2026-11-19T00:00:00Z',
				updated_at: '2026-11-19T00:00:00Z'
			}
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
	},
	'cli-runtimes': {
		office_id: 'office-hq',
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
				runtime_id: 'codex',
				display_name: 'Codex CLI',
				binary_name: 'codex',
				protocol: 'app_server',
				provider_type: 'openai',
				installed: true,
				binary_path: '/usr/local/bin/codex'
			},
			{
				runtime_id: 'agy',
				display_name: 'Antigravity CLI',
				binary_name: 'agy',
				protocol: 'acp',
				provider_type: 'google',
				installed: true,
				binary_path: '/usr/local/bin/agy'
			},
			{
				runtime_id: 'gemini',
				display_name: 'Gemini CLI',
				binary_name: 'gemini',
				protocol: 'acp',
				provider_type: 'google',
				installed: false
			},
			{
				runtime_id: 'kimi',
				display_name: 'Kimi Code CLI',
				binary_name: 'kimi',
				protocol: 'acp',
				provider_type: 'moonshot',
				installed: false
			},
			{
				runtime_id: 'pi',
				display_name: 'Pi ACP',
				binary_name: 'pi-acp',
				protocol: 'acp',
				provider_type: 'pi',
				installed: false
			}
		]
	}
};

export interface ServeAgentSetupReadsOptions {
	cliRuntimes?: () => { status: number; json: unknown };
	providerConnections?: (includeArchived: boolean) => { status: number; json: unknown };
}

export async function serveAgentSetupReads(page: Page, options?: ServeAgentSetupReadsOptions) {
	await page.route(
		/\/api\/v1\/organizations\/[^/]+\/(provider-connections(?:\/bindings)?|model-profiles|cli-runtimes)(\?.*)?$/,
		(route) => {
			if (route.request().method() !== 'GET') return route.fallback();
			const url = new URL(route.request().url());
			const key = url.pathname.split('/').slice(5).join('/');
			if (key === 'provider-connections' && options?.providerConnections) {
				const includeArchived = url.searchParams.get('include_archived') === 'true';
				const reply = options.providerConnections(includeArchived);
				return route.fulfill({ status: reply.status, json: reply.json });
			}
			if (key === 'provider-connections') {
				const includeArchived = url.searchParams.get('include_archived') === 'true';
				const base = READS['provider-connections'] as {
					connections: { archived?: boolean }[];
				};
				const connections = includeArchived
					? base.connections
					: base.connections.filter((c) => c.archived !== true);
				return route.fulfill({ status: 200, json: { result: { connections } } });
			}
			if (key === 'cli-runtimes' && options?.cliRuntimes) {
				const reply = options.cliRuntimes();
				return route.fulfill({ status: reply.status, json: reply.json });
			}
			if (key === 'cli-runtimes') {
				const base = READS['cli-runtimes'] as {
					office_id: string;
					runtimes: { installed: boolean }[];
				};
				const installedParam = url.searchParams.get('installed');
				const officeId = url.searchParams.get('office_id') ?? base.office_id;
				const runtimes =
					installedParam === 'true'
						? base.runtimes.filter((r) => r.installed)
						: installedParam === 'false'
							? base.runtimes.filter((r) => !r.installed)
							: base.runtimes;
				return route.fulfill({ status: 200, json: { result: { office_id: officeId, runtimes } } });
			}
			return route.fulfill({ status: 200, json: { result: READS[key] } });
		}
	);
}
