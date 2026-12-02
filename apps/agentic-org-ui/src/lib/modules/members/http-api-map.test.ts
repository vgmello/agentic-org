import { describe, expect, it } from 'vitest';
import { decodeAgentBlocker, decodeAgentPresence, decodeSessionTurn } from './http-api-map';
import { durationFact } from './present';

// Shape of org_proto::sessions::SessionSummaryView (member.session_list); it carries no state.
const view = (over: Record<string, unknown>) => ({
	session_id: 'sess-1',
	format: 'claude_jsonl',
	started_at: '2026-12-01T10:00:00Z',
	size_bytes: 10,
	subagent_count: 0,
	...over
});

describe('decodeSessionTurn', () => {
	it.each([
		['live session', { is_live: true }, 'running'],
		['past session', { is_live: false }, 'ended'],
		['is_live missing', {}, 'ended'],
		['is_live not a boolean', { is_live: 'yes' }, 'ended']
	])('%s', (_name, over, state) => {
		expect(decodeSessionTurn(view(over))?.state).toBe(state);
	});

	it('a past session ends at its last write and never reads as running or unstarted', () => {
		const turn = decodeSessionTurn(view({ is_live: false, updated_at: '2026-12-01T10:05:00Z' }))!;
		expect(turn.endedAt).toBe('2026-12-01T10:05:00Z');
		const text = durationFact(turn, Date.parse('2026-12-02T10:00:00Z'));
		expect(text).not.toMatch(/running|hasn't started|waiting/);
	});
});

// Wire shapes as org_proto::sessions serializes them (`Blocker` is `#[serde(tag = "kind")]`; presence is
// `MemberPresence` in snake_case).
describe('session presence and blocker', () => {
	it.each([
		['available', 'available'],
		['busy', 'working'],
		['needs_you', 'needs_you'],
		['waiting_for_answer', 'waiting_answer'],
		['unable_to_run', 'unable_to_run'],
		['paused', 'paused'],
		['dreaming', undefined],
		[undefined, undefined]
	])('presence %s', (wire, id) => {
		expect(decodeAgentPresence(wire)?.id).toBe(id);
	});

	it.each([
		[
			'approval',
			{ kind: 'approval', approval_id: 'apr-1', tool: 'Bash' },
			{ kind: 'approval', approvalId: 'apr-1', tool: 'Bash' }
		],
		[
			'ask with a target',
			{ kind: 'ask', target_member_id: 'ana', ask_id: 'msg-1' },
			{ kind: 'ask', askId: 'msg-1', targetMemberId: 'ana' }
		],
		[
			'ask without a target',
			{ kind: 'ask', target_member_id: null, ask_id: 'msg-1' },
			{ kind: 'ask', askId: 'msg-1' }
		],
		['stall', { kind: 'stall' }, { kind: 'stall' }],
		[
			'recovery',
			{ kind: 'recovery_required', reason: 'the last turn was interrupted' },
			{ kind: 'recovery_required', reason: 'the last turn was interrupted' }
		],
		['absent', undefined, undefined],
		['unknown kind', { kind: 'quota', approval_id: 'apr-1', tool: 'Bash' }, undefined],
		['approval missing its id', { kind: 'approval', tool: 'Bash' }, undefined]
	])('blocker: %s', (_name, wire, want) => {
		expect(decodeAgentBlocker(wire)).toEqual(want);
	});

	it('only the live row carries a blocker', () => {
		const blocker = { kind: 'stall' };
		expect(decodeSessionTurn(view({ is_live: true, blocker }))?.blocker).toEqual(blocker);
		expect(decodeSessionTurn(view({ is_live: false, blocker }))?.blocker).toBeUndefined();
	});
});
