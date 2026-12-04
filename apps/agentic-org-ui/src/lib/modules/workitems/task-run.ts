// The assignee agent's queued run on task inspect (`TASK-333.44`, org-proto `TaskRunView`), as Run-line copy.
// Absent means no run waits for that agent on this task; unknown states or blocker kinds claim nothing.
import type { Member } from '$lib/proto';
import type { TaskStatus } from './types';
import { asNonEmptyStr, asRec } from '$lib/platform/http/decode';
import {
	agentBlockerCopy,
	decodeAgentBlocker,
	queuedText
} from '$lib/platform/workspace/agent-blocker';

/** `inboxRef` names the Inbox item that clears the blocker. */
export interface TaskRun {
	text: string;
	inboxRef?: string;
}

export function decodeTaskRun(
	raw: unknown,
	members: ReadonlyMap<string, Member>,
	status?: TaskStatus
): TaskRun | undefined {
	// A closed task has no live run: a stale queued/blocked run must not show as Queued.
	if (status === 'done' || status === 'cancelled') return undefined;
	const r = asRec(raw);
	const id = asNonEmptyStr(r?.member_id);
	if (!r || !id || (r.state !== 'queued' && r.state !== 'blocked')) return undefined;
	const nameOf = (m: string) => members.get(m)?.name;
	// The blocker is only sent when the viewer may read the agent's session.
	if (r.blocker === undefined || r.blocker === null)
		return { text: r.state === 'queued' ? queuedText(id, nameOf) : 'Blocked' };
	const blocker = decodeAgentBlocker(r.blocker);
	return blocker && agentBlockerCopy(blocker, nameOf);
}

/** The run line already shows this blocker: both name the same Inbox item (structured ids, never text). */
export function runCarriesNeedsMe(
	run: TaskRun | undefined,
	needsMe: { inboxItemId?: string } | null | undefined
): boolean {
	return !!run?.inboxRef && !!needsMe?.inboxItemId && run.inboxRef === needsMe.inboxItemId;
}
