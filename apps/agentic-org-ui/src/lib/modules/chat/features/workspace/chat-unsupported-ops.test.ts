// T-A645: Request invitation is offered only when the chat API can take it.
import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import { channelOps } from '$lib/modules/messaging/channel-edit';
import { createHttpChatApi } from '$lib/modules/messaging/http-api';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import NonMemberBar from './NonMemberBar.svelte';

const httpApi = createHttpChatApi({
	http: {} as GatewayHttpTransport,
	subscribe: () => () => {}
});

const barHtml = (requestInvitation: boolean) =>
	render(NonMemberBar, {
		props: {
			view: { owner: false, action: 'request' },
			onjoin: async () => {},
			onrequest: requestInvitation ? async () => {} : undefined
		}
	}).body;

describe('Chat controls follow the chat API', () => {
	it('the HTTP API cannot pin, hand back or take invitation requests', () => {
		const ops = channelOps(httpApi);
		expect([ops.pin, ops.handBack, ops.requestInvitation]).toEqual([false, false, false]);
		expect(httpApi.supports('chat.accept_handoff')).toBe(true);
	});
	it('the mock engine keeps all three', () => {
		const ops = channelOps({});
		expect([ops.pin, ops.handBack, ops.requestInvitation]).toEqual([true, true, true]);
	});
	it('the non-member bar offers Request invitation only when it can be sent', () => {
		expect(barHtml(true)).toContain('Request invitation');
		const without = barHtml(channelOps(httpApi).requestInvitation);
		expect(without).not.toContain('Request invitation');
		expect(without).toContain('Ask a member to invite you');
	});
});
