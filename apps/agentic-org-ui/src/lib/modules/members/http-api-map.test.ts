import { describe, expect, it } from 'vitest';
import { decodeSessionTurn } from './http-api-map';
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
	it('reports a kept transcript only when it has bytes', () => {
		expect(decodeSessionTurn(view({ size_bytes: 10 }))?.hasLog).toBe(true);
		expect(decodeSessionTurn(view({ size_bytes: 0 }))?.hasLog).toBe(false);
	});
	it.each([
		['live session', { is_live: true }, 'running'],
		['past session', { is_live: false }, 'ended'],
		[
			'live with an approval blocker',
			{
				is_live: true,
				blocker: { kind: 'approval', approval_id: 'a1', tool: 'bash', inbox_ref: 'I-1' }
			},
			'blocked'
		],
		['live with a stall blocker', { is_live: true, blocker: { kind: 'stall' } }, 'blocked'],
		[
			'live with a recovery blocker',
			{ is_live: true, blocker: { kind: 'recovery_required', reason: 'crashed' } },
			'recovery_required'
		],
		['live with an unknown blocker', { is_live: true, blocker: { kind: 'zzz' } }, 'running'],
		['past with a blocker', { is_live: false, blocker: { kind: 'stall' } }, 'ended'],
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
describe('session blocker', () => {
	it('only the live row carries a blocker', () => {
		const blocker = { kind: 'stall' };
		expect(decodeSessionTurn(view({ is_live: true, blocker }))?.blocker).toEqual(blocker);
		expect(decodeSessionTurn(view({ is_live: false, blocker }))?.blocker).toBeUndefined();
	});
});
