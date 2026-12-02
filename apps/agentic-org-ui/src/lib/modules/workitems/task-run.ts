// The assignee agent's queued run on task inspect (`TASK-333.44`, org-proto `TaskRunView`).
// Absent means no run waits for that agent on this task; unknown states or blocker kinds claim nothing.
import type { Member } from '$lib/proto';
import { asNonEmptyStr, asRec, asStr } from '$lib/platform/http/decode';

type Who = { id: string; name: string };

export type TaskRunBlocker =
	| { kind: 'ask'; target: Who | null }
	| { kind: 'approval'; tool: string; inboxItemId?: string }
	| { kind: 'stall' }
	| { kind: 'recovery_required'; reason: string };

export interface TaskRun {
	agent: Who;
	state: 'queued' | 'blocked';
	/** Only when the viewer may read the agent's session. */
	blocker?: TaskRunBlocker;
}

const who = (id: string, members: ReadonlyMap<string, Member>): Who => ({
	id,
	name: members.get(id)?.name ?? id
});

function decodeBlocker(
	raw: unknown,
	agent: Member | undefined,
	agentId: string,
	members: ReadonlyMap<string, Member>
): TaskRunBlocker | undefined {
	const r = asRec(raw);
	switch (r?.kind) {
		case 'ask': {
			const target = asNonEmptyStr(r.target_member_id);
			return asNonEmptyStr(r.ask_id)
				? { kind: 'ask', target: target ? who(target, members) : null }
				: undefined;
		}
		case 'approval': {
			const approval = asNonEmptyStr(r.approval_id);
			const tool = asNonEmptyStr(r.tool);
			// shortcut: rebuilds approvals_source.rs's Inbox reference `{office}:tool_approval:{member}:{approval}`;
			// use run.blocker.inbox_ref once the backend sends it (TASK-376).
			const office = agent?.office_id;
			if (!approval || !tool) return undefined;
			return office
				? { kind: 'approval', tool, inboxItemId: `${office}:tool_approval:${agentId}:${approval}` }
				: { kind: 'approval', tool };
		}
		case 'stall':
			return { kind: 'stall' };
		case 'recovery_required': {
			const reason = asStr(r.reason);
			return reason === undefined ? undefined : { kind: 'recovery_required', reason };
		}
		default:
			return undefined;
	}
}

export function decodeTaskRun(
	raw: unknown,
	members: ReadonlyMap<string, Member>
): TaskRun | undefined {
	const r = asRec(raw);
	const id = asNonEmptyStr(r?.member_id);
	if (!r || !id || (r.state !== 'queued' && r.state !== 'blocked')) return undefined;
	if (r.blocker === undefined || r.blocker === null)
		return { agent: who(id, members), state: r.state };
	const blocker = decodeBlocker(r.blocker, members.get(id), id, members);
	return blocker ? { agent: who(id, members), state: r.state, blocker } : undefined;
}

/** Copy for the task's Run line; `inboxItemId` names the Inbox item that clears the blocker. */
export function taskRunCopy(run: TaskRun): { text: string; inboxItemId?: string } {
	const b = run.blocker;
	if (!b) return { text: run.state === 'queued' ? `Queued for ${run.agent.name}` : 'Blocked' };
	switch (b.kind) {
		case 'approval':
			return { text: `Waiting on approval for ${b.tool}`, inboxItemId: b.inboxItemId };
		case 'ask':
			return { text: `Waiting for an answer from ${b.target?.name ?? 'someone'}` };
		case 'stall':
			return { text: 'Stalled' };
		case 'recovery_required':
			return { text: `Needs recovery: ${b.reason}` };
	}
}
