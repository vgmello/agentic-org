import {
	unwrapGatewayResult,
	type GatewayHttpTransport,
	type GatewayReply
} from '$lib/platform/http/gateway-errors';
import { isBuiltInAgent, type AppError } from '$lib/proto';
import type { OrgApi } from './api';
import { newId } from './commands';

/** What an agent's Edit changes: who it is, never how it runs. An empty `focus` clears it. */
export interface AgentIdentityChange {
	name?: string;
	role?: string;
	title?: string;
	focus?: string;
}

/**
 * Pause, resume, offboard and edit an agent, over the hiring routes `agents/set-status`, `agents/offboard` and
 * `agents/update` (apps/agentic-org-web hiring_routes.rs). The office allows the owner, or a person leading the
 * agent's team or one above it (`may_manage_employee`); the UI shows the controls by the same rule
 * (`canManageAgent`) and still takes the office's `not_authorized`. Each call carries a fresh `command_id` and the
 * version the caller saw: the office refuses a stale one with `conflict` and changes nothing.
 */
export interface AgentLifecycleApi {
	/** Without `seenVersion`, acts on the agent's current version. */
	setPaused(
		organizationId: string,
		memberId: string,
		paused: boolean,
		seenVersion?: number
	): Promise<void>;
	/** A state, not a deletion: the record and handle stay. */
	offboard(organizationId: string, memberId: string, seenVersion?: number): Promise<void>;
	update(
		organizationId: string,
		memberId: string,
		change: AgentIdentityChange,
		seenVersion?: number
	): Promise<void>;
}

const notAllowed = (message: string): AppError => ({
	source: 'api',
	code: 'not_authorized',
	message
});

export function createAgentLifecycle(deps: {
	http: Pick<GatewayHttpTransport, 'submit'>;
	orgApi: Pick<OrgApi, 'view'>;
	newId?: () => string;
}): AgentLifecycleApi {
	const makeId = deps.newId ?? newId;

	/** The agent as the office has it now, and the version to act on. */
	async function target(organizationId: string, memberId: string, seenVersion?: number) {
		const { snapshot } = await deps.orgApi.view(organizationId);
		const member = snapshot.members.find((m) => m.id === memberId && m.kind === 'agent');
		if (!member) {
			throw {
				source: 'api',
				code: 'not_found',
				message: "That agent isn't in the organization any more."
			} satisfies AppError;
		}
		return { member, version: seenVersion ?? member.version };
	}

	async function post(
		organizationId: string,
		route: 'set-status' | 'offboard' | 'update',
		refused: string,
		params: Record<string, unknown>
	): Promise<void> {
		let reply: GatewayReply;
		try {
			reply = await deps.http.submit(
				`/api/v1/organizations/${encodeURIComponent(organizationId)}/agents/${route}`,
				{ command_id: makeId(), ...params }
			);
		} catch {
			throw {
				source: 'api',
				code: 'unavailable',
				message: 'The change could not be confirmed.'
			} satisfies AppError;
		}
		unwrapGatewayResult(reply, refused);
	}

	return Object.freeze<AgentLifecycleApi>({
		async setPaused(organizationId, memberId, paused, seenVersion) {
			const { member, version } = await target(organizationId, memberId, seenVersion);
			if (isBuiltInAgent(member)) throw notAllowed('Built-in agents cannot be paused or resumed.');
			await post(organizationId, 'set-status', 'The change was refused.', {
				member_id: memberId,
				expected_version: version,
				paused
			});
		},

		async offboard(organizationId, memberId, seenVersion) {
			const { member, version } = await target(organizationId, memberId, seenVersion);
			if (isBuiltInAgent(member)) throw notAllowed('Built-in agents cannot be offboarded.');
			await post(organizationId, 'offboard', 'The offboarding was refused.', {
				member_id: memberId,
				expected_version: version
			});
		},

		async update(organizationId, memberId, change, seenVersion) {
			const { member, version } = await target(organizationId, memberId, seenVersion);
			if (isBuiltInAgent(member) && (change.name ?? change.role) !== undefined) {
				throw notAllowed('Built-in agents cannot change name or role.');
			}
			const focus = change.focus?.trim();
			await post(organizationId, 'update', 'The edit was refused.', {
				member_id: memberId,
				expected_version: version,
				...(change.name !== undefined ? { name: change.name.trim() } : {}),
				...(change.role !== undefined ? { role_text: change.role.trim() } : {}),
				...(change.title !== undefined ? { title: change.title.trim() } : {}),
				...(focus ? { focus } : {}),
				...(focus === '' ? { clear_focus: true } : {})
			});
		}
	});
}
