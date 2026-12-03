// Mock for src/lib/modules/organization/agent-lifecycle-api.ts: the real lifecycle client, with the hiring routes
// answered by the org mock's member commands so Pause/Resume, Offboard and Edit change the mock as before.
import { orgApi } from '$lib/modules/organization/api';
import { toAppError } from '$lib/proto';
import type { OrgCommandInput } from '../../src/lib/modules/organization/commands';
import { createAgentLifecycle } from '../../src/lib/modules/organization/agent-lifecycle';

type Body = Record<string, unknown> & { member_id: string; expected_version: number };

const commandFor: Record<string, (p: Body) => OrgCommandInput> = {
	'set-status': ({ member_id, expected_version, paused }) => ({
		method: 'member.set_agent_status',
		params: { member_id, expected_version, status: paused ? 'paused' : 'active' }
	}),
	offboard: ({ member_id, expected_version }) => ({
		method: 'member.offboard',
		params: { member_id, expected_version }
	}),
	update: ({ member_id, expected_version, name, role_text, title, focus, clear_focus }) =>
		({
			method: 'member.update_agent',
			params: { member_id, expected_version, name, role: role_text, title, focus, clear_focus }
		}) as OrgCommandInput
};

export const agentLifecycle = createAgentLifecycle({
	orgApi,
	http: {
		async submit(path, body) {
			const [, org, route] = /organizations\/([^/]+)\/agents\/([^/]+)$/.exec(path)!;
			try {
				await orgApi.command(decodeURIComponent(org), commandFor[route](body as Body));
				return { status: 200, body: { result: {} } };
			} catch (e) {
				const { code, message } = toAppError(e);
				return { status: 400, body: { error: { code, message } } };
			}
		}
	}
});
