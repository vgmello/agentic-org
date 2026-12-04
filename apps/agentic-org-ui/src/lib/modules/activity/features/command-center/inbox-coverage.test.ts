import { describe, expect, it } from 'vitest';
import type { InboxItem } from '$lib/modules/inbox/types';
import type { ActivityRow } from '../../types';
import { ActivityInboxCoverage } from './inbox-coverage';

function openInboxItem(id: string, created_at: string): InboxItem {
	return {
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
	};
}

function snoozedRow(id: string, messageId: string): ActivityRow {
	return {
		id,
		at: '2026-11-25T12:00:00Z',
		actor: { id: 'm1', name: 'Owner', kind: 'person' },
		kind: 'decision',
		action: 'decision',
		text: id,
		teamIds: [],
		projectIds: [],
		memberIds: ['m1'],
		snoozedChatMessageId: messageId
	};
}

describe('ActivityInboxCoverage', () => {
	it('retains cached open items outside a partial Inbox page and withdraws a covered omission', () => {
		const coverage = new ActivityInboxCoverage();
		const older = openInboxItem('older', '2026-11-25T10:00:00Z');
		const covered = openInboxItem('covered', '2026-11-25T12:00:00Z');
		const newest = openInboxItem('newest', '2026-11-25T13:00:00Z');

		const read = coverage.begin('org-a');
		coverage.reconcile(read, {
			references: [newest.id],
			coveredAfterMs: Date.parse('2026-11-25T11:00:00Z')
		});
		const partial = coverage.mergeInbox(read, [newest], [older, covered]);
		expect(partial).toEqual([newest, older]);

		const complete = coverage.begin('org-a');
		coverage.reconcile(complete, { references: [newest.id] });
		expect(coverage.mergeInbox(complete, [newest], partial)).toEqual([newest]);
	});

	it('fences older open-inbox reads when a mailbox denial arrives', () => {
		const coverage = new ActivityInboxCoverage();
		const staleRead = coverage.begin('org-a');
		const denialRead = coverage.begin('org-a');

		const pruning = coverage.reconcile(denialRead, { references: [], denied: true });
		expect(pruning).toEqual({ openInbox: true, mailbox: true, snoozedChat: false });

		const openItem = openInboxItem('secret', '2026-11-25T12:00:00Z');
		expect(coverage.keepsInboxItem(openItem, pruning)).toBe(false);
		expect(coverage.mergeInbox(staleRead, [openItem], [])).toEqual([]);

		const freshRead = coverage.begin('org-a');
		expect(coverage.mergeInbox(freshRead, [openItem], [])).toEqual([openItem]);
	});

	it('prevents an older complete snoozed read from pruning a newer observed snoozed message', () => {
		const coverage = new ActivityInboxCoverage();
		const olderCompleteRead = coverage.begin('org-a');
		const newerPartialRead = coverage.begin('org-a');

		const newerRow = snoozedRow('inbox:s2', 'msg-2');
		expect(coverage.filterFeedRows(newerPartialRead, [newerRow])).toEqual([newerRow]);

		// Older complete read arrives after newer partial observation -> ignored.
		const pruning = coverage.reconcile(olderCompleteRead, undefined, {
			complete: true,
			messageIds: ['msg-1']
		});
		expect(pruning).toBeUndefined();

		// Newer complete read prunes absent snoozed messages.
		const newestCompleteRead = coverage.begin('org-a');
		const nextPruning = coverage.reconcile(newestCompleteRead, undefined, {
			complete: true,
			messageIds: ['msg-1']
		});
		expect(nextPruning).toEqual({ openInbox: false, mailbox: false, snoozedChat: true });
		expect(coverage.keepsRow(newerRow, nextPruning)).toBe(false);
		expect(coverage.keepsRow(snoozedRow('inbox:s1', 'msg-1'), nextPruning)).toBe(true);
	});
});
