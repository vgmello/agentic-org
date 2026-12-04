import { describe, expect, it } from 'vitest';
import type { OrgSnapshot } from '$lib/proto';
import { deriveDecisionSpotlight } from './spotlight';
import type { InboxItem } from './types';
import { recRiskLabelFor } from './work-spotlight';

const snapshot: OrgSnapshot = { position: { epoch: 1, seq: 1 }, teams: [], members: [] };

const inboxItem = (extra: Partial<InboxItem> = {}): InboxItem => ({
	id: 'item-1',
	kind: 'approval',
	source: 'Run approval',
	title: 'Approve the deploy',
	who: { id: 'agent-1', name: 'Kai', kind: 'agent' },
	why: 'It needs you',
	created_at: '2026-11-27T10:00:00Z',
	actions: ['approve'],
	state: 'open',
	...extra
});

describe('Home spotlight for an Inbox item', () => {
	it('claims no review and no risk when the item carries a recommendation but no such field', () => {
		const [decision] = deriveDecisionSpotlight([], snapshot, 'owner-1', Date.now(), [
			inboxItem({ recommendation: 'Approve it.' })
		]);

		expect(decision.proof.label).toBe('Ready to review');
		expect(decision.proof.tone).toBe('muted');
		expect(decision.recRiskLabel).toBeUndefined();
		expect(decision.risk).toBeUndefined();
	});

	it('does not invent a Low risk recommendation label for ok tone', () => {
		expect(recRiskLabelFor('ok')).toBeUndefined();
		expect(recRiskLabelFor('neutral')).toBeUndefined();
		expect(recRiskLabelFor('warn')).toBe('Investigate');
		expect(recRiskLabelFor('bad')).toBe('Use caution');
	});
});
