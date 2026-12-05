import { expect, it, vi } from 'vitest';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import type { EventStreamHandlers, Subscription } from '$lib/platform/http/events';

const controller = vi.hoisted(() => ({
	read: vi.fn<GatewayHttpTransport['read']>(),
	submit: vi.fn<GatewayHttpTransport['submit']>(),
	subscribeEvents:
		vi.fn<(subs: readonly Subscription[], handlers: EventStreamHandlers) => () => void>()
}));

const sessionHooks = vi.hoisted(() => ({
	stateListeners: new Set<(state: { kind: string }) => void>(),
	endedListeners: new Set<() => void>()
}));

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		state: { kind: 'signed-in', session: { instance_id: 'instance-1', organizations: [] } },
		controller: () => controller,
		sessionGeneration: 1,
		onStateChanged: (fn: (state: { kind: string }) => void) => {
			sessionHooks.stateListeners.add(fn);
			return () => sessionHooks.stateListeners.delete(fn);
		},
		onSessionEnded: (fn: () => void) => {
			sessionHooks.endedListeners.add(fn);
			return () => sessionHooks.endedListeners.delete(fn);
		}
	}
}));

import { chatApi } from './api';

it('hands each Chat read its transport options unchanged', async () => {
	const ok = (result: unknown) => ({ status: 200, body: { result } });
	controller.read.mockImplementation(async (path) =>
		path.endsWith('/conversations') ? ok({ conversations: [{ id: 'c' }] }) : ok({ channels: [] })
	);
	controller.submit.mockResolvedValue(ok({ messages: [] }));
	const { signal } = new AbortController();
	await chatApi.snapshot('org-1', signal);
	const base = '/api/v1/organizations/org-1/chat';
	expect(controller.read.mock.calls).toEqual([
		[`${base}/conversations`, signal, { retainRefusalOnCancel: true }],
		[`${base}/channels`, signal, undefined]
	]);
	expect(controller.submit.mock.calls).toEqual([
		[
			`${base}/messages/list`,
			{ conversation: 'c', limit: 100 },
			signal,
			{ retainRefusalOnCancel: true }
		]
	]);
});

it('subscribes from the positions its first load reports, so a change made during that load still arrives', async () => {
	const ok = (result: unknown) => ({ status: 200, body: { result } });
	controller.read.mockImplementation(async (path) =>
		path.endsWith('/conversations')
			? ok({
					conversations: [],
					org_position: { epoch: 2, seq: 41 },
					messaging_position: { incarnation: 'boot-7', seq: 9 }
				})
			: ok({ channels: [] })
	);
	controller.subscribeEvents.mockReturnValue(() => {});
	const snap = await chatApi.snapshot('org-1');
	const listener = vi.fn();
	chatApi.subscribe('org-1', snap.positions, listener);

	const [subscriptions, handlers] = controller.subscribeEvents.mock.calls[0];
	const scope = { kind: 'organization', instance_id: 'instance-1', org_id: 'org-1' };
	expect(subscriptions).toEqual([
		{ scope, feed: 'organization', cursor: 'org:org-1:2:41' },
		{ scope, feed: 'messaging', cursor: 'msg:org-1:boot-7:9' },
		{ scope, feed: 'presence' }
	]);
	// The web replays what was committed after those positions, that is, during the load.
	await handlers.onChange?.({
		type: 'change',
		scope,
		feed: 'messaging',
		cursor: 'msg:org-1:boot-7:10',
		event: 'message.received',
		data: {}
	});
	expect(listener).toHaveBeenCalledOnce();
});

it('clears cachedSnapshot immediately on sign-out and session end', async () => {
	const ok = (result: unknown) => ({ status: 200, body: { result } });
	controller.read.mockImplementation(async (path) =>
		path.endsWith('/conversations') ? ok({ conversations: [{ id: 'c' }] }) : ok({ channels: [] })
	);
	controller.submit.mockResolvedValue(ok({ messages: [] }));

	await chatApi.snapshot('org-1');
	expect(chatApi.cachedSnapshot?.('org-1')).toBeDefined();
	for (const fn of sessionHooks.stateListeners) fn({ kind: 'signed-out' });
	expect(chatApi.cachedSnapshot?.('org-1')).toBeUndefined();

	await chatApi.snapshot('org-1');
	expect(chatApi.cachedSnapshot?.('org-1')).toBeDefined();
	for (const fn of sessionHooks.endedListeners) fn();
	expect(chatApi.cachedSnapshot?.('org-1')).toBeUndefined();
});
