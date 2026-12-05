import type { Page } from '@playwright/test';

// The org-scoped reads Agent setup's Connections and Runtimes pages make (setup-readers.ts), in the wire shape.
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
}

export async function serveAgentSetupReads(page: Page, options?: ServeAgentSetupReadsOptions) {
	await page.route(
		/\/api\/v1\/organizations\/[^/]+\/(provider-connections(?:\/bindings)?|model-profiles|cli-runtimes)(\?.*)?$/,
		(route) => {
			const url = new URL(route.request().url());
			const key = url.pathname.split('/').slice(5).join('/');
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
