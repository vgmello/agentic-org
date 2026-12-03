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
		newOperationId: () => 'operation-1',
		onSessionEnded: () => () => {}
	}
}));

import { inboxApi } from './api';

it('hands each Inbox read its transport options unchanged', async () => {
	const ok = (result: unknown) => ({ status: 200, body: { result } });
	controller.read.mockImplementation(async (path) =>
		path.endsWith('/inbox') ? ok({ items: [], degraded: [] }) : ok({ pending: [] })
	);
	controller.submit.mockResolvedValue(ok({ items: [] }));
	const { signal } = new AbortController();
	await inboxApi.list('org-1', signal);
	expect(controller.read.mock.calls).toEqual([
		['/api/v1/organizations/org-1/inbox', signal, { retainRefusalOnCancel: true }],
		['/api/v1/organizations/org-1/external-auth/pending', signal, undefined]
	]);
	expect(controller.submit.mock.calls).toEqual([
		['/api/v1/organizations/org-1/chat/inbox', { state: 'snoozed', limit: 100 }, signal, undefined]
	]);
});
