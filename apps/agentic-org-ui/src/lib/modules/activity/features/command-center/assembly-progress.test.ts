import { describe, expect, it } from 'vitest';
import type { Member, OrgSnapshot, WorkItemSummary } from '$lib/proto';
import { assemblyChipProgress, itemElapsedSeconds, sumElapsedSeconds } from './assembly-progress';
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
	it('puts progressPct and real elapsed time on chips built from work items', () => {
		const now = Date.parse('2026-12-05T03:00:00.000Z');
		const snapshot = {
			members: [agent],
			areas: [],
			projects: [],
			teams: []
		} as unknown as OrgSnapshot;
		const activeItem: WorkItemSummary = {
			...item(4, 3, 'ag1'),
			effort: 3,
			created_at: '2026-12-05T01:30:00.000Z',
			updated_at: '2026-12-05T02:00:00.000Z'
		};
		const lanes = buildLanesForProject('p1', [activeItem], [], snapshot, new Map(), 'owner', now);
		const chips = lanes.flatMap((l) => Object.values(l.stages).flat());
		expect(chips).toHaveLength(1);
		expect(chips[0].progressPct).toBe(75);
		expect(chips[0].agentFirstName).toBe('Ada');
		expect(chips[0].effort).toBe(3);
		expect(chips[0].totalSeconds).toBe(5400);
		expect(chips[0].totalTimeLabel).toBe('1.5h');
		expect(chips[0].tooltip).toContain('Effort 3 points');
		expect(chips[0].tooltip).toContain('Total time 1.5h');
		expect(lanes[0].totalSeconds).toBe(5400);
	});
});

describe('itemElapsedSeconds & sumElapsedSeconds', () => {
	const now = Date.parse('2026-12-05T03:00:00.000Z');
	const timestamps = {
		created_at: '2026-12-05T01:00:00.000Z',
		updated_at: '2026-12-05T02:30:00.000Z'
	};

	it('omits queued items and computes real elapsed time for active and merged stages', () => {
		expect(itemElapsedSeconds(timestamps, 'queue', now)).toBeUndefined();
		expect(itemElapsedSeconds(timestamps, 'agents', now)).toBe(2 * 3600);
		expect(itemElapsedSeconds(timestamps, 'ci', now)).toBe(2 * 3600);
		expect(itemElapsedSeconds(timestamps, 'review', now)).toBe(2 * 3600);
		expect(itemElapsedSeconds(timestamps, 'merged', now)).toBe(90 * 60);
		expect(itemElapsedSeconds({ created_at: '', updated_at: '' }, 'agents', now)).toBeUndefined();
	});

	it('sums real durations and returns null when none exist', () => {
		expect(sumElapsedSeconds([undefined, null])).toBeNull();
		expect(sumElapsedSeconds([1800, undefined, 3600])).toBe(5400);
	});
});
