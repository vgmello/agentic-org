import { expect, it, vi } from 'vitest';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';

const controller = vi.hoisted(() => ({
	read: vi.fn<GatewayHttpTransport['read']>(),
	submit: vi.fn<GatewayHttpTransport['submit']>()
}));

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		state: { kind: 'signed-in', session: { instance_id: 'instance-1', organizations: [] } },
		controller: () => controller,
		sessionGeneration: 1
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
