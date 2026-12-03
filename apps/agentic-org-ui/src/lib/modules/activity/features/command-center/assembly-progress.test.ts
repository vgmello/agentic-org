import { describe, expect, it } from 'vitest';
import type { Member, OrgSnapshot, WorkItemSummary } from '$lib/proto';
import { assemblyChipProgress } from './assembly-progress';
import { buildLanesForProject } from './assembly-stages';

const agent = { id: 'ag1', kind: 'agent', name: 'Ada Lovelace' } as Member;
const person = { id: 'p1', kind: 'person', name: 'Pat Smith' } as Member;

function item(total: number, done: number, assignee?: string): WorkItemSummary {
	return {
		id: 'w1',
		short_id: 'T-1',
		number: 1,
		kind: 'task',
		status: 'in_progress',
		title: 'Work',
		assignee_id: assignee,
		checklist: { total, done, required_left: total - done }
	} as WorkItemSummary;
}

describe('assemblyChipProgress', () => {
	it('has no percent for an empty checklist (0/0)', () => {
		expect(assemblyChipProgress(item(0, 0), agent).progressPct).toBeUndefined();
	});
	it('reports 75% for 3/4', () => {
		expect(assemblyChipProgress(item(4, 3), agent).progressPct).toBe(75);
	});
	it('reports 100% for 4/4', () => {
		expect(assemblyChipProgress(item(4, 4), agent).progressPct).toBe(100);
	});
	it('shows no agent for an unassigned task', () => {
		expect(assemblyChipProgress(item(4, 3), undefined).agentFirstName).toBeUndefined();
	});
	it('shows the assignee agent first name only', () => {
		expect(assemblyChipProgress(item(4, 3), agent).agentFirstName).toBe('Ada');
		expect(assemblyChipProgress(item(4, 3), person).agentFirstName).toBeUndefined();
	});
});

describe('Assembly chips carry progress', () => {
	it('puts progressPct on chips built from work items', () => {
		const snapshot = {
			members: [agent],
			areas: [],
			projects: [],
			teams: []
		} as unknown as OrgSnapshot;
		const lanes = buildLanesForProject('p1', [item(4, 3, 'ag1')], [], snapshot, new Map(), 'owner');
		const chips = lanes.flatMap((l) => Object.values(l.stages).flat());
		expect(chips).toHaveLength(1);
		expect(chips[0].progressPct).toBe(75);
		expect(chips[0].agentFirstName).toBe('Ada');
	});
});
