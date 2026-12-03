import { describe, expect, it } from 'vitest';
import { agentBlockerCopy, decodeAgentBlocker, queuedText } from './agent-blocker';

// Fixtures follow org-proto `sessions::Blocker` serde (tag `kind`, snake_case).
const agent = { id: 'kai', officeId: 'office-hq' };
const nameOf = (id: string) => (id === 'ana' ? 'Ana' : undefined);
const copy = (wire: unknown, who: { id: string; officeId?: string } = agent) => {
	const b = decodeAgentBlocker(wire);
	return b && agentBlockerCopy(b, who, nameOf);
};

describe('agent blocker', () => {
	it.each([
		[
			'approval',
			{ kind: 'approval', approval_id: 'ap-1', tool: 'Bash' },
			{ text: 'Waiting on approval for Bash', inboxRef: 'office-hq:tool_approval:kai:ap-1' }
		],
		[
			'ask to a member',
			{ kind: 'ask', target_member_id: 'ana', ask_id: 'q1' },
			{ text: 'Waiting for an answer from Ana' }
		],
		[
			'ask to an unresolved member',
			{ kind: 'ask', target_member_id: '0193abc', ask_id: 'q1' },
			{ text: 'Waiting for an answer from someone' }
		],
		[
			'ask with no target',
			{ kind: 'ask', target_member_id: null, ask_id: 'q1' },
			{ text: 'Waiting for an answer from someone' }
		],
		['stall', { kind: 'stall' }, { text: 'Stalled' }],
		[
			'recovery',
			{ kind: 'recovery_required', reason: '<b>disk full</b>' },
			{ text: 'Needs recovery: <b>disk full</b>' }
		]
	])('%s', (_name, wire, expected) => {
		expect(copy(wire)).toEqual(expected);
	});

	it('an approval without a known office has no Inbox reference', () => {
		expect(copy({ kind: 'approval', approval_id: 'ap-1', tool: 'Bash' }, { id: 'kai' })).toEqual({
			text: 'Waiting on approval for Bash'
		});
	});

	it.each([
		['absent', undefined],
		['unknown kind', { kind: 'quota', approval_id: 'ap-1', tool: 'Bash' }],
		['approval missing its id', { kind: 'approval', tool: 'Bash' }],
		['approval with an empty id', { kind: 'approval', approval_id: '', tool: 'Bash' }],
		['ask with an empty id', { kind: 'ask', target_member_id: 'ana', ask_id: '' }]
	])('claims nothing when %s', (_name, wire) => {
		expect(decodeAgentBlocker(wire)).toBeUndefined();
	});

	it('queued names the agent, or someone when unresolved', () => {
		expect(queuedText('ana', nameOf)).toBe('Queued for Ana');
		expect(queuedText('0193abc', nameOf)).toBe('Queued for someone');
	});
});
