import { describe, expect, it } from 'vitest';
import type { Member } from '$lib/proto';
import { decodeTaskRun } from './task-run';

const members = new Map([
	['a1', { id: 'a1', name: 'Probe', office_id: 'hq' }],
	['a2', { id: 'a2', name: 'Unplaced' }]
] as unknown as [string, Member][]);
const approval = { kind: 'approval', approval_id: 'p1', tool: 'Bash' };

describe('decodeTaskRun', () => {
	it.each([
		['an unknown state', { member_id: 'a1', state: 'running' }, undefined],
		['a missing member', { state: 'queued' }, undefined],
		['blocked without a blocker', { member_id: 'a1', state: 'blocked' }, { text: 'Blocked' }],
		[
			'an approval with its inbox_ref',
			{
				member_id: 'a1',
				state: 'blocked',
				blocker: { ...approval, inbox_ref: 'hq:tool_approval:a1:p1' }
			},
			{ text: 'Waiting on approval for Bash', inboxRef: 'hq:tool_approval:a1:p1' }
		]
	])('%s', (_case, raw, expected) => {
		expect(decodeTaskRun(raw, members)).toEqual(expected);
	});
});

describe('decodeTaskRun by task status', () => {
	const queued = { member_id: 'a1', state: 'queued' };
	it('shows no run on a done or cancelled task', () => {
		expect(decodeTaskRun(queued, members, 'done')).toBeUndefined();
		expect(decodeTaskRun(queued, members, 'cancelled')).toBeUndefined();
	});
	it('still shows the queued run on an open task', () => {
		expect(decodeTaskRun(queued, members, 'in_progress')?.text).toMatch(/queued/i);
	});
});
