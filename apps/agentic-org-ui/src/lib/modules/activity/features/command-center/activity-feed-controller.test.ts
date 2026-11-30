import { describe, expect, it, vi } from 'vitest';
import type { ActivityFeedResult, ActivityPage, ActivityRow } from '$lib/modules/activity/types';
import { ActivityFeedController } from './activity-feed-controller.svelte';

function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (reason?: unknown) => void;
	const promise = new Promise<T>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}

function sampleRow(id: string): ActivityRow {
	return {
		id,
		kind: 'work',
		action: 'task-done',
		actor: { id: 'm1', name: 'Ada', kind: 'agent' },
		text: `Finished ${id}`,
		projectIds: [],
		teamIds: [],
		memberIds: [],
		at: '2026-11-26T10:00:00Z'
	};
}

describe('ActivityFeedController race & disposal guards', () => {
	it('ignores stale in-flight feed responses after an organization switch', async () => {
		let currentOrg = 'org-a';
		const reqA = deferred<{ rows: ActivityRow[]; more: number }>();
		const reqB = deferred<{ rows: ActivityRow[]; more: number }>();

		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: (id) => (id === 'org-a' ? reqA.promise : reqB.promise)
			},
			inboxApi: { list: async () => [] },
			getOrganizationId: () => currentOrg,
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});

		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		currentOrg = 'org-b';
		ctrl.resetMainScope();
		ctrl.fetchMainFeed('org-b', { kind: 'all' }, true);

		reqB.resolve({ rows: [sampleRow('b-1')], more: 0 });
		await Promise.resolve();
		await Promise.resolve();
		expect(ctrl.activityRows?.map((r) => r.id)).toEqual(['b-1']);

		// Late stale response from org-a must be dropped.
		reqA.resolve({ rows: [sampleRow('a-stale')], more: 5 });
		await Promise.resolve();
		await Promise.resolve();
		expect(ctrl.activityRows?.map((r) => r.id)).toEqual(['b-1']);
		expect(ctrl.feedMore).toBe(0);
	});

	it('reconciles live denial and regrant across Activity and Inbox without accepting in-flight evidence', async () => {
		const target = { id: 'root', conversationId: 'conv', with: 'Channel' };
		const denied: ActivityRow = { ...sampleRow('denied'), kind: 'conversation', thread: target };
		const sibling = { ...denied, id: 'sibling', thread: { ...target, id: 'other-root' } };
		const inboxRow = {
			...sampleRow('inbox-linked'),
			kind: 'decision' as const,
			conversationId: 'conv'
		};
		const otherConversation = {
			...denied,
			id: 'other',
			thread: { ...target, conversationId: 'other' }
		};
		const rows = [denied, sibling, otherConversation];
		const granted = ['conv', 'other'];
		let source = Promise.resolve({
			rows,
			more: 0,
			authorizedConversationIds: granted as string[] | undefined
		});
		const decision = deferred<Awaited<typeof source>>();
		const inboxItem = {
			id: 'linked',
			kind: 'decision' as const,
			source: 'Chat ask',
			title: 'Linked',
			who: denied.actor,
			why: 'Linked preview',
			created_at: denied.at,
			actions: [],
			state: 'open' as const,
			open: { path: '/chat?c=conv&m=ask', label: 'Chat' }
		};
		const nonChat = {
			...inboxItem,
			id: 'work-inbox',
			open: { path: '/work?c=conv', label: 'Work' }
		};
		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: (_id, query) => (query.kind === 'decision' ? decision.promise : source)
			},
			inboxApi: { list: async () => [inboxItem, nonChat] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		await source;
		await Promise.resolve();
		expect(ctrl.activityRows).toEqual(rows);
		expect(ctrl.directInboxItems?.map(({ id }) => id)).toEqual(['linked', 'work-inbox']);

		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
		source = Promise.resolve({ rows: [], more: 0, authorizedConversationIds: ['other'] });
		ctrl.onActivityChanged('org-a');
		await source;
		expect(ctrl.activityRows).toEqual([otherConversation]);
		expect(ctrl.directInboxItems).toEqual([nonChat]);

		decision.resolve({ rows: [inboxRow], more: 0, authorizedConversationIds: granted });
		await decision.promise;
		expect(ctrl.decisionRows).toEqual([]);
		expect(ctrl.activityRows).toEqual([otherConversation]);

		source = Promise.resolve({ rows, more: 0, authorizedConversationIds: undefined });
		ctrl.onActivityChanged('org-a');
		await source;
		expect(ctrl.activityRows).toEqual([otherConversation]);

		const fresh = { ...denied, preview: 'Fresh after regrant' };
		source = Promise.resolve({
			rows: [fresh, sibling],
			more: 0,
			authorizedConversationIds: granted
		});
		ctrl.onActivityChanged('org-a');
		await source;
		await Promise.resolve();
		expect(ctrl.activityRows).toHaveLength(3);
		expect(ctrl.activityRows).toEqual(expect.arrayContaining([fresh, sibling, otherConversation]));
		expect(ctrl.directInboxItems?.map(({ id }) => id)).toEqual(['linked', 'work-inbox']);
	});

	it('applies an earlier-started feed denial after a newer visible listing and fences pending grants', async () => {
		const chat: ActivityRow = {
			...sampleRow('chat'),
			kind: 'conversation',
			thread: { id: 'root', conversationId: 'conv', with: 'Channel' }
		};
		const work = sampleRow('work');
		const visible = { rows: [chat, work], more: 0, authorizedConversationIds: ['conv'] };
		const denial = deferred<ActivityFeedResult>();
		const inFlightGrant = deferred<ActivityFeedResult>();
		let source = Promise.resolve<ActivityFeedResult>(visible);
		const ctrl = new ActivityFeedController({
			activityApi: { feed: () => source },
			inboxApi: { list: async () => [] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => true,
			refreshShell: async () => undefined
		});

		source = denial.promise;
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
		source = Promise.resolve(visible);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		await source;
		expect(ctrl.activityRows).toEqual([chat, work]);

		source = inFlightGrant.promise;
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		denial.resolve({
			rows: [],
			more: 0,
			authorizedConversationIds: [],
			deniedConversationIds: ['conv']
		});
		await denial.promise;
		expect(ctrl.activityRows).toEqual([work]);

		inFlightGrant.resolve(visible);
		await inFlightGrant.promise;
		expect(ctrl.activityRows).toEqual([work]);

		source = Promise.resolve(visible);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		await source;
		expect(ctrl.activityRows).toEqual([chat, work]);
	});

	it('withdraws missing message-only Inbox rows without removing uncaptured older samples or Work rows', async () => {
		const reference = 'hq:msg:m1';
		const openMailbox = { reference, createdAtMs: Date.parse('2026-11-26T10:00:00Z') };
		const mailboxRow = {
			...sampleRow(`inbox:${reference}`),
			kind: 'conversation' as const,
			openMailbox,
			href: { path: '/chat?m=m1', label: 'Open in Chat' }
		};
		const old = {
			...mailboxRow,
			id: 'inbox:hq:msg:m0',
			openMailbox: { reference: 'hq:msg:m0', createdAtMs: openMailbox.createdAtMs - 1 }
		};
		const work = sampleRow('work');
		const oldFlight = deferred<Pick<ActivityPage, 'rows' | 'more' | 'openMailbox'>>();
		let source: Pick<ActivityPage, 'rows' | 'more' | 'openMailbox'> = {
			rows: [mailboxRow, old, work],
			more: 0,
			openMailbox: { references: [reference, old.openMailbox.reference] }
		};
		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: async (_id, query) => (query.kind === 'decision' ? oldFlight.promise : source)
			},
			inboxApi: { list: async () => [] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		await vi.waitFor(() => expect(ctrl.activityRows).toHaveLength(3));
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);

		source = { rows: [], more: 0 };
		ctrl.onActivityChanged('org-a');
		await Promise.resolve();
		expect(ctrl.activityRows).toHaveLength(3);

		source = {
			rows: [],
			more: 0,
			openMailbox: { references: [], coveredAfterMs: openMailbox.createdAtMs - 1 }
		};
		ctrl.onActivityChanged('org-a');
		await vi.waitFor(() => expect(ctrl.activityRows).toHaveLength(2));
		expect(ctrl.activityRows).toEqual(expect.arrayContaining([old, work]));

		oldFlight.resolve({
			rows: [{ ...mailboxRow, kind: 'decision' }],
			more: 0,
			openMailbox: { references: [reference] }
		});
		await vi.waitFor(() => expect(ctrl.decisionRows).toEqual([]));
	});

	it('ignores in-flight responses after dispose()', async () => {
		const req = deferred<{ rows: ActivityRow[]; more: number }>();
		const ctrl = new ActivityFeedController({
			activityApi: { feed: () => req.promise },
			inboxApi: { list: async () => [] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});

		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		ctrl.dispose();

		req.resolve({ rows: [sampleRow('after-dispose')], more: 0 });
		await Promise.resolve();
		await Promise.resolve();

		expect(ctrl.activityRows).toBeUndefined();
		expect(ctrl.feedPhase).toBe('loading');
	});
});
