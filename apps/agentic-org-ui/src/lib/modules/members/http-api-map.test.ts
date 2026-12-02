import { describe, expect, it } from 'vitest';
import { decodeSessionTurn } from './http-api-map';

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
});
