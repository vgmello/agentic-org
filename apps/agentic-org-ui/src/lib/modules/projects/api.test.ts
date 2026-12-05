import { afterEach, describe, expect, it, vi } from 'vitest';
import type { EventStreamHandlers, Subscription } from '$lib/platform/http/events';

const { session, subscribeEvents, unsubscribe } = vi.hoisted(() => {
	const unsubscribe = () => {};
	return {
		unsubscribe,
		session: {
			state: { kind: 'signed-in', session: { instance_id: 'instance-1', organizations: [] } } as {
				kind: string;
				session?: { instance_id: string; organizations: [] };
			}
		},
		subscribeEvents: vi.fn<
			(subscriptions: readonly Subscription[], handlers: EventStreamHandlers) => () => void
		>(() => unsubscribe)
	};
});

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		get state() {
			return session.state;
		},
		controller: () => ({ subscribeEvents })
	}
}));
vi.mock('$lib/modules/organization/api', () => ({ orgApi: {} }));
vi.mock('$lib/modules/workitems/api', () => ({ workItemsApi: {} }));

import { watchProjectFilesAccess } from './api';

const scope = { kind: 'organization', instance_id: 'instance-1', org_id: 'org-1' } as const;

function change(cursor: string) {
	return {
		type: 'change',
		feed: 'organization',
		scope,
		cursor,
		event: 'organization.changed',
		data: {}
	} as const;
}

afterEach(() => {
	subscribeEvents.mockClear();
	session.state = {
		kind: 'signed-in',
		session: { instance_id: 'instance-1', organizations: [] }
	};
});

describe('watchProjectFilesAccess', () => {
	it('subscribes to the signed-in organization feed and asks for a first check once ready when unseeded', async () => {
		const onInvalidated = vi.fn();
		const stop = watchProjectFilesAccess('org-1', undefined, onInvalidated);

		expect(stop).toBe(unsubscribe);
		expect(subscribeEvents).toHaveBeenCalledOnce();
		const [subscriptions, handlers] = subscribeEvents.mock.calls[0];
		expect(subscriptions).toEqual([{ scope, feed: 'organization' }]);
		expect(subscriptions[0]).not.toHaveProperty('cursor');
		expect(handlers.onReady).toBeTypeOf('function');

		await handlers.onReady?.({ type: 'ready', subscriptions: [] });
		expect(onInvalidated).toHaveBeenCalledExactlyOnceWith();
	});

	it('resumes after a known position and does not re-check on ready', () => {
		watchProjectFilesAccess('org-1', { epoch: 2, seq: 17 }, vi.fn());

		const [subscriptions, handlers] = subscribeEvents.mock.calls[0];
		expect(subscriptions).toEqual([{ scope, feed: 'organization', cursor: 'org:org-1:2:17' }]);
		expect(handlers.onReady).toBeUndefined();
	});

	it('reports the changed log position, and nothing for foreign or malformed cursors or a resync', async () => {
		const onInvalidated = vi.fn();
		watchProjectFilesAccess('org-1', { epoch: 2, seq: 17 }, onInvalidated);
		const [, handlers] = subscribeEvents.mock.calls[0];

		await handlers.onChange?.(change('org:org-1:2:18'));
		await handlers.onChange?.(change('org:org-2:9:99'));
		await handlers.onChange?.(change('org:org-1:2:not-a-seq'));
		await handlers.onResync?.({
			type: 'resync',
			feed: 'organization',
			scope,
			reason: 'snapshot_required'
		});

		expect(onInvalidated.mock.calls).toEqual([
			[{ epoch: 2, seq: 18 }],
			[undefined],
			[undefined],
			[]
		]);
	});

	it('does not subscribe without a signed-in session', () => {
		session.state = { kind: 'signed-out' };
		const onInvalidated = vi.fn();
		const stop = watchProjectFilesAccess('org-1', undefined, onInvalidated);

		expect(subscribeEvents).not.toHaveBeenCalled();
		expect(stop).toBeTypeOf('function');
		stop();
		expect(onInvalidated).not.toHaveBeenCalled();
	});
});
