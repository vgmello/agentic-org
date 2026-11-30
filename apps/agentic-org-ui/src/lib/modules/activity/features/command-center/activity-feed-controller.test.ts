import { describe, expect, it } from 'vitest';
import type { ActivityRow } from '$lib/modules/activity/types';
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

	it('suppresses every root in a denied conversation across cached, buffered, and refreshed rows', async () => {
		const target = { id: 'root', conversationId: 'conv', with: 'Channel' };
		const denied: ActivityRow = { ...sampleRow('denied'), kind: 'conversation', thread: target };
		const sibling = { ...denied, id: 'sibling', thread: { ...target, id: 'other-root' } };
		const otherConversation = {
			...denied,
			id: 'other',
			thread: { ...target, conversationId: 'other-conv' }
		};
		const rows = [denied, sibling, otherConversation];
		let source = Promise.resolve({ rows, more: 0 });
		const ctrl = new ActivityFeedController({
			activityApi: { feed: () => source },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		await source;
		expect(ctrl.activityRows).toEqual(rows);

		const refreshing = deferred<{ rows: ActivityRow[]; more: number }>();
		source = refreshing.promise;
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		ctrl.handleLiveRow('org-a', { ...sibling, id: 'same-conversation-buffered' });
		ctrl.denyConversation('org-a', target.conversationId);
		expect(ctrl.activityRows).toEqual([otherConversation]);
		refreshing.resolve({ rows, more: 0 });
		await source;
		ctrl.handleLiveRow('org-a', { ...sibling, id: 'same-conversation-live' });
		expect(ctrl.activityRows).toEqual([otherConversation]);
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
