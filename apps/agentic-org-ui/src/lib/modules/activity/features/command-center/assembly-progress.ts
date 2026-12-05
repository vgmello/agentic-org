import type { Member, WorkItemSummary } from '$lib/proto';
import type { AssemblyStage } from './assembly-types';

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

/**
 * Real elapsed seconds for a pipeline item:
 * - `queue`: undefined (not yet started)
 * - `merged`: `updated_at - created_at` when both are valid and non-negative
 * - `agents` / `ci` / `review`: `nowMs - created_at` (live ticking while open)
 * Returns `undefined` when timestamps are missing or invalid rather than inventing a duration.
 */
export function itemElapsedSeconds(
	item: Pick<WorkItemSummary, 'created_at' | 'updated_at'>,
	stage: AssemblyStage,
	nowMs: number
): number | undefined {
	if (stage === 'queue') return undefined;
	const createdMs = Date.parse(item.created_at);
	if (!Number.isFinite(createdMs)) return undefined;
	const endMs = stage === 'merged' ? Date.parse(item.updated_at) : nowMs;
	if (!Number.isFinite(endMs) || endMs < createdMs) return undefined;
	return Math.floor((endMs - createdMs) / 1000);
}

/** Sums real elapsed seconds; returns `null` when no item contributed a valid duration. */
export function sumElapsedSeconds(values: Iterable<number | null | undefined>): number | null {
	let sum = 0;
	let count = 0;
	for (const v of values) {
		if (v === null || v === undefined || !Number.isFinite(v) || v < 0) continue;
		sum += Math.floor(v);
		count += 1;
	}
	return count > 0 ? sum : null;
}
