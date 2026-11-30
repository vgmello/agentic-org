import { expect, it, vi } from 'vitest';
import type { EventStreamHandlers, Subscription } from '$lib/platform/http/events';

const { subscribeEvents } = vi.hoisted(() => ({
	subscribeEvents: vi.fn<
		(subscriptions: readonly Subscription[], handlers: EventStreamHandlers) => () => void
	>(() => () => {})
}));

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		state: {
			kind: 'signed-in',
			session: {
				instance_id: 'instance-1',
				organizations: [{ org_id: 'org-1', office_ids: ['hq'] }]
			}
		},
		controller: () => ({
			read: async () => ({ status: 503, body: {} }),
			subscribeEvents
		})
	}
}));

import { activityApi } from './api';

it('listens for office messaging invalidations on the gateway organization scope', async () => {
	const onInvalidated = vi.fn();
	const unwatch = activityApi.onThreadInvalidated('org-1', onInvalidated);
	const stop = await activityApi.subscribe('org-1', vi.fn());
	const [subscriptions, handlers] = subscribeEvents.mock.calls[0];
	const scope = { kind: 'organization', instance_id: 'instance-1', org_id: 'org-1' } as const;
	expect(subscriptions.filter(({ feed }) => feed === 'messaging')).toEqual([
		{ scope, feed: 'messaging' }
	]);
	await handlers.onChange?.({
		type: 'change',
		feed: 'messaging',
		scope,
		cursor: 'msg:org-1:3',
		event: 'message.state_changed',
		data: {}
	});
	await handlers.onResync?.({
		type: 'resync',
		feed: 'organization',
		scope,
		reason: 'snapshot_required'
	});
	expect(onInvalidated).toHaveBeenCalledTimes(2);
	unwatch();
	stop();
});
