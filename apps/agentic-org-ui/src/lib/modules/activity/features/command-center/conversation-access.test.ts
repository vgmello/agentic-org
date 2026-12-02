import { expect, it } from 'vitest';
import type { InboxItem } from '$lib/modules/inbox/types';
import { ConversationAccess } from './conversation-access';

it.each([false, true])(
	'requires confirmed history to restore revoked access (whole inventory: %s)',
	(whole) => {
		const access = new ConversationAccess();
		const listed = ['revoked', 'retained', 'unselected'];
		const reconcile = (confirmedHistoryConversationIds: string[]) =>
			access.reconcileFeed(
				access.begin('org-a'),
				true,
				{ rows: [], more: 0, authorizedConversationIds: listed, confirmedHistoryConversationIds },
				[]
			);

		reconcile(['revoked', 'retained']);
		expect(access.allows('unselected')).toBe(true);
		access.deny(whole ? undefined : 'revoked');
		reconcile(['retained']);
		expect(access.allows('retained')).toBe(true);
		expect(access.allows('unselected')).toBe(!whole);
		expect(access.allows('revoked')).toBe(false);
		reconcile(listed);
		expect(access.allows('revoked')).toBe(true);
		reconcile([]);
		expect(access.allows('revoked')).toBe(true);
	}
);

it('retains cached open items outside a partial Inbox page and withdraws a covered omission', () => {
	const access = new ConversationAccess();
	const open = (id: string, created_at: string): InboxItem => ({
		id: `hq:msg:${id}`,
		kind: 'decision',
		title: id,
		source: 'Inbox',
		who: { id: 'm1', name: 'Owner', kind: 'person' },
		why: id,
		created_at,
		actions: [],
		state: 'open',
		fromOpenInbox: true
	});
	const older = open('older', '2026-11-25T10:00:00Z');
	const covered = open('covered', '2026-11-25T12:00:00Z');
	const newest = open('newest', '2026-11-25T13:00:00Z');
	const read = access.begin('org-a');
	access.reconcileInbox(read, {
		references: [newest.id],
		coveredAfterMs: Date.parse('2026-11-25T11:00:00Z')
	});
	const partial = access.mergeInbox(read, [newest], [older, covered]);
	expect(partial).toEqual([newest, older]);

	const complete = access.begin('org-a');
	access.reconcileInbox(complete, { references: [newest.id] });
	expect(access.mergeInbox(complete, [newest], partial)).toEqual([newest]);
});
