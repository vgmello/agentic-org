import type { Member, WorkItemSummary } from '$lib/proto';

export interface AssemblyChipProgress {
	/** Whole percent from the checklist; absent when the task has no checklist. */
	progressPct?: number;
	/** First name of the assignee, only when the assignee is an agent. */
	agentFirstName?: string;
}

function firstNameOf(name: string | undefined): string | undefined {
	if (!name) return undefined;
	const first = name.trim().split(/\s+/)[0];
	return first || undefined;
}

/** Checklist done/total as a whole percent; undefined when there is no checklist. */
export function checklistProgressPct(checklist: WorkItemSummary['checklist']): number | undefined {
	if (checklist.total <= 0) return undefined;
	const done = Math.min(Math.max(checklist.done, 0), checklist.total);
	return Math.round((done * 100) / checklist.total);
}

/** Progress and agent for one Assembly chip: real checklist counts and the assignee agent only. */
export function assemblyChipProgress(
	item: Pick<WorkItemSummary, 'checklist'>,
	assignee: Member | undefined
): AssemblyChipProgress {
	return {
		progressPct: checklistProgressPct(item.checklist),
		agentFirstName: assignee?.kind === 'agent' ? firstNameOf(assignee.name) : undefined
	};
}
