import { describe, expect, it } from 'vitest';
import { isInboxRefusedForNonOwner } from '$lib/modules/inbox/access';
import type { OrgSnapshot } from '$lib/proto';
import { ActivityFeedController } from './activity-feed-controller.svelte';
import { deriveActivityCommandCenter } from './assembly-model';

const refused = { source: 'api', code: 'not_authorized', message: 'Inbox is owner-only' };
const outage = { source: 'api', code: 'internal', message: 'not_authorized (just words)' };

function controller(error: unknown, viewerIsOwner?: boolean) {
	return new ActivityFeedController({
		activityApi: { feed: async () => ({ rows: [], more: 0 }) },
		inboxApi: { list: () => Promise.reject(error) },
		getOrganizationId: () => 'org-a',
		getActiveAllQuery: () => ({ kind: 'all' }),
		getActiveDecisionQuery: () => ({ kind: 'decision' }),
		isDecisionTabActive: () => false,
		refreshShell: async () => undefined,
		...(viewerIsOwner === undefined ? {} : { viewerIsOwner: () => viewerIsOwner })
	});
}

async function settle(ctrl: ActivityFeedController) {
	ctrl.fetchInbox('org-a', true);
	for (let i = 0; i < 5; i++) await Promise.resolve();
}

function derive(ctrl: ActivityFeedController) {
	return deriveActivityCommandCenter({
		snapshot: { members: [], teams: [], projects: [] } as unknown as OrgSnapshot,
		organizationName: 'Acme',
		workItems: [],
		inboxItems: ctrl.inboxPhase === 'ready' ? (ctrl.directInboxItems ?? []) : [],
		activityRows: [],
		projectScope: 'all',
		inboxPhase: ctrl.inboxPhase,
		nowMs: Date.UTC(2026, 11, 3)
	});
}

describe('Activity Inbox refusal', () => {
	it('decides by structured code and role only', () => {
		expect(isInboxRefusedForNonOwner(refused, false)).toBe(true);
		expect(isInboxRefusedForNonOwner(refused, true)).toBe(false);
		expect(isInboxRefusedForNonOwner(outage, false)).toBe(false);
	});

	it('a non-owner refused the Inbox sees the empty state, not "Inbox unavailable"', async () => {
		const ctrl = controller(refused, false);
		await settle(ctrl);
		expect(ctrl.inboxPhase).toBe('ready');
		expect(ctrl.directInboxItems).toEqual([]);
		const model = derive(ctrl);
		expect(JSON.stringify(model)).not.toMatch(/unavailable/i);
		expect(model.releaseGates.find((g) => g.id === 'approvals')?.statusLabel).toBe('Clear');
	});

	it('an owner whose Inbox read really fails still sees it unavailable', async () => {
		for (const error of [refused, outage]) {
			const ctrl = controller(error, true);
			await settle(ctrl);
			expect(ctrl.inboxPhase).toBe('error');
			expect(JSON.stringify(derive(ctrl))).toMatch(/Inbox unavailable/);
		}
	});

	it('a non-owner with a genuine outage still sees it unavailable', async () => {
		const ctrl = controller(outage, false);
		await settle(ctrl);
		expect(ctrl.inboxPhase).toBe('error');
	});
});
