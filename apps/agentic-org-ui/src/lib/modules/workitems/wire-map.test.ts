import { describe, expect, it } from 'vitest';
import type { OrgSnapshot } from '$lib/proto';
import { buildOrgLookup, mapTaskDetail } from './wire-map';
import type { WireTaskInspect } from './wire-types';

const lookup = buildOrgLookup({ teams: [], members: [] } as unknown as OrgSnapshot, []);
const viewer = { employee: null, teamIds: [], owner: true };
const closed = (task: Partial<WireTaskInspect['task']>, history: WireTaskInspect['history'] = []) =>
	mapTaskDetail(
		{
			task: {
				id: 't1',
				key: 'T-1',
				revision: 3,
				team_id: 'team',
				type: 'task',
				title: 'Probe',
				status: 'done',
				priority: 'normal',
				...task
			},
			history
		},
		lookup,
		viewer
	);

describe('task Output', () => {
	it('shows the closing summary, then a free-text resolution, and nothing for a bare word', () => {
		expect(
			closed({
				final_summary: {
					text: 'Shipped',
					at: '2026-12-03T10:00:00Z',
					by_kind: 'agent',
					by_id: 'a1'
				}
			}).completion
		).toMatchObject({ text: 'Shipped', at: '2026-12-03T10:00:00Z', by: { id: 'a1' } });
		expect(
			closed({ resolution: 'branch is v1-probe' }, [
				{
					task_id: 't1',
					revision: 3,
					occurred_at: '2026-12-03T09:00:00Z',
					actor_kind: 'agent',
					actor_id: 'a2',
					change: { type: 'status_changed', to: 'done', resolution: 'branch is v1-probe' }
				}
			]).completion
		).toMatchObject({ text: 'branch is v1-probe', at: '2026-12-03T09:00:00Z', by: { id: 'a2' } });
		expect(closed({ resolution: 'Completed' }).completion).toBeNull();
	});

	it('drops a closing summary whose required fields are missing or wrong-typed', () => {
		const ok = { text: 'Shipped', at: '2026-12-03T10:00:00Z', by_kind: 'agent', by_id: 'a1' };
		const bad = (patch: Record<string, unknown>) =>
			closed({ final_summary: { ...ok, ...patch } as never }).completion;
		expect(bad({ at: 12345 })).toBeNull();
		expect(bad({ by_kind: undefined })).toBeNull();
		expect(bad({ by_id: '' })).toBeNull();
		expect(bad({})).toMatchObject({ text: 'Shipped', at: ok.at, by: { id: 'a1', kind: 'agent' } });
	});

	it('derives real startedAt and cycleSeconds from status_changed history events', () => {
		const task = closed(
			{
				created_at: '2026-12-03T08:00:00Z',
				updated_at: '2026-12-03T11:00:00Z'
			},
			[
				{
					task_id: 't1',
					revision: 2,
					occurred_at: '2026-12-03T09:00:00Z',
					actor_kind: 'agent',
					actor_id: 'a1',
					change: { type: 'status_changed', from: 'todo', to: 'in_progress' }
				},
				{
					task_id: 't1',
					revision: 3,
					occurred_at: '2026-12-03T11:00:00Z',
					actor_kind: 'agent',
					actor_id: 'a1',
					change: { type: 'status_changed', from: 'in_progress', to: 'done' }
				}
			]
		);
		expect(task.time.startedAt).toBe('2026-12-03T09:00:00Z');
		expect(task.time.leadSeconds).toBe(3 * 3600);
		expect(task.time.cycleSeconds).toBe(2 * 3600);
	});
});
