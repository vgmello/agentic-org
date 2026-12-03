import { describe, expect, it } from 'vitest';
import type { Member } from '$lib/proto';
import { decodeTaskRun, taskRunCopy } from './task-run';

// Fixtures follow org-proto `TaskRunView` / `sessions::Blocker` serde (tag `kind`, snake_case,
// `blocker` skipped when absent).
const members = new Map<string, Member>([
	['kai', { id: 'kai', name: 'Kai', kind: 'agent', office_id: 'office-hq' } as Member],
	['ana', { id: 'ana', name: 'Ana', kind: 'person' } as Member]
]);
const run = (state: string, blocker?: unknown) => ({
	member_id: 'kai',
	state,
	...(blocker === undefined ? {} : { blocker })
});
const copy = (raw: unknown) => {
	const decoded = decodeTaskRun(raw, members);
	return decoded && taskRunCopy(decoded);
};

describe('decodeTaskRun', () => {
	it.each([
		['queued, no blocker', run('queued'), { text: 'Queued for Kai' }],
		['blocked, blocker hidden', run('blocked'), { text: 'Blocked' }],
		[
			'approval',
			run('blocked', { kind: 'approval', approval_id: 'ap-1', tool: 'Bash' }),
			{ text: 'Waiting on approval for Bash', inboxItemId: 'office-hq:tool_approval:kai:ap-1' }
		],
		[
			'ask to a member',
			run('blocked', { kind: 'ask', target_member_id: 'ana', ask_id: 'q1' }),
			{ text: 'Waiting for an answer from Ana' }
		],
		[
			'ask with no target',
			run('blocked', { kind: 'ask', target_member_id: null, ask_id: 'q1' }),
			{ text: 'Waiting for an answer from someone' }
		],
		['stall', run('blocked', { kind: 'stall' }), { text: 'Stalled' }],
		[
			'recovery',
			run('blocked', { kind: 'recovery_required', reason: '<b>disk full</b>' }),
			{ text: 'Needs recovery: <b>disk full</b>' }
		]
	])('%s', (_name, raw, expected) => {
		expect(copy(raw)).toEqual(expected);
	});

	it.each([
		['absent', undefined],
		['unknown state', run('running')],
		['unknown blocker kind', run('blocked', { kind: 'budget' })],
		['approval missing its id', run('blocked', { kind: 'approval', tool: 'Bash' })],
		['no member', { state: 'queued' }]
	])('claims nothing when %s', (_name, raw) => {
		expect(decodeTaskRun(raw, members)).toBeUndefined();
	});
});
