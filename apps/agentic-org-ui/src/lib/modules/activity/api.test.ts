import { expect, it, vi } from 'vitest';
import type { EventStreamHandlers, Subscription } from '$lib/platform/http/events';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';

const { subscribeEvents, read, submit } = vi.hoisted(() => ({
	subscribeEvents: vi.fn<
		(subscriptions: readonly Subscription[], handlers: EventStreamHandlers) => () => void
	>(() => () => {}),
	read: vi.fn<GatewayHttpTransport['read']>(async () => ({ status: 503, body: {} })),
	submit: vi.fn<GatewayHttpTransport['submit']>(async () => ({ status: 503, body: {} }))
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
		controller: () => ({ read, submit, subscribeEvents }),
		onSessionEnded: () => () => {}
	}
}));

vi.mock('$lib/modules/organization/api', () => ({
	orgApi: { view: async () => ({ snapshot: { members: [] } }) }
}));

import { activityApi } from './api';

it('listens for office messaging invalidations on the gateway organization scope', async () => {
	const onInvalidated = vi.fn();
	const unwatch = activityApi.onThreadInvalidated('org-1', onInvalidated);
	const stop = await activityApi.subscribe('org-1', undefined, vi.fn());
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

it('hands each Activity chat read its transport options unchanged', async () => {
	const base = '/api/v1/organizations/org-1/chat';
	read.mockResolvedValueOnce({ status: 200, body: { result: { conversations: [{ id: 'c' }] } } });
	submit.mockResolvedValueOnce({
		status: 200,
		body: { result: { messages: [{ id: 'root', conversation_id: 'c', thread_id: 'root' }] } }
	});
	const { signal } = new AbortController();
	await activityApi.thread('org-1', { conversationId: 'c', id: 'root' }, signal);
	expect(read).toHaveBeenCalledExactlyOnceWith(`${base}/conversations`, signal, {
		retainRefusalOnCancel: true
	});
	expect(submit).toHaveBeenCalledExactlyOnceWith(
		`${base}/messages/list`,
		{ conversation: 'c', limit: 30, thread_id: 'root' },
		signal,
		{ retainRefusalOnCancel: true }
	);
});

it('subscribes only to feeds the web delivers, all on the organization scope', async () => {
	subscribeEvents.mockClear();
	const stop = await activityApi.subscribe('org-1', undefined, vi.fn());
	const [subscriptions] = subscribeEvents.mock.calls[0];
	const scope = { kind: 'organization', instance_id: 'instance-1', org_id: 'org-1' } as const;
	expect(subscriptions).toEqual([
		{ scope, feed: 'organization' },
		{ scope, feed: 'messaging' },
		{ scope, feed: 'presence' }
	]);
	stop();
});
