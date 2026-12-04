import { expect, it, vi } from 'vitest';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import { readChatFeed } from './http-chat';

it('reports a complete authorized inventory before a sibling history settles', async () => {
	const history = Promise.withResolvers<void>();
	const request = Promise.withResolvers<void>();
	const observe = vi.fn();
	const feed = readChatFeed(
		{
			read: async () => ({ status: 200, body: { result: { conversations: [{ id: 'other' }] } } }),
			submit: async () => {
				request.resolve();
				await history.promise;
				return { status: 200, body: { result: { messages: [] } } };
			}
		},
		'org-a',
		{},
		undefined,
		observe
	);
	try {
		await request.promise;
		expect(observe).toHaveBeenCalledExactlyOnceWith({ inventory: ['other'] });
	} finally {
		history.resolve();
		await feed;
	}
});

it('withdraws only conversations authoritatively denied after the visibility listing', async () => {
	const conversations = ['missing', 'forbidden', 'temporary', 'visible'].map((id) => ({ id }));
	const statuses = new Map([
		['missing', 404],
		['forbidden', 403],
		['temporary', 503]
	]);
	const feed = await readChatFeed(
		{
			read: async () => ({ status: 200, body: { ok: true, result: { conversations } } }),
			submit: async (_path, body) => {
				const { conversation } = body as { conversation: string };
				const status = statuses.get(conversation);
				return status
					? { status, body: {} }
					: {
							status: 200,
							body: {
								ok: true,
								result: { messages: [{ id: 'root', conversation_id: conversation }] }
							}
						};
			}
		},
		'org-a',
		{}
	);
	expect(feed.authorizedConversationIds).toEqual(['temporary', 'visible']);
	expect(feed.confirmedHistoryConversationIds).toEqual(['visible']);
	expect(feed.deniedConversationIds).toEqual(['missing', 'forbidden']);
	expect(feed.messages.map(({ id }) => id)).toEqual(['root']);
});

it('requires valid conversation history before confirming regained access', async () => {
	const histories = {
		empty: [],
		valid: [{ id: 'filed', conversation_id: 'valid' }],
		malformed: [null],
		mixed: [{ id: 'usable', conversation_id: 'mixed' }, {}],
		missing: undefined
	};
	const conversations = Object.keys(histories).map((id) => ({ id }));
	const feed = await readChatFeed(
		{
			read: async () => ({ status: 200, body: { result: { conversations } } }),
			submit: async (_path, body) => {
				const { conversation } = body as { conversation: keyof typeof histories };
				return { status: 200, body: { result: { messages: histories[conversation] } } };
			}
		},
		'org-a',
		{}
	);
	expect(feed.confirmedHistoryConversationIds).toEqual(['empty', 'valid']);
	expect(feed.messages.map(({ id }) => id)).toEqual(['filed', 'usable']);
});

it('files a message only under the conversation its conversation_id names', async () => {
	const histories = {
		filed: [{ id: 'filed', conversation_id: 'filed' }],
		missing: [{ id: 'missing' }],
		nonString: [{ id: 'non-string', conversation_id: 123 }],
		mismatched: [{ id: 'mismatched', conversation_id: 'filed' }]
	};
	const conversations = Object.keys(histories).map((id) => ({ id }));
	const feed = await readChatFeed(
		{
			read: async () => ({ status: 200, body: { result: { conversations } } }),
			submit: async (_path, body) => {
				const { conversation } = body as { conversation: keyof typeof histories };
				return { status: 200, body: { result: { messages: histories[conversation] } } };
			}
		},
		'org-a',
		{}
	);
	expect(feed.messages.map(({ id, conversationId }) => [id, conversationId])).toEqual([
		['filed', 'filed']
	]);
	expect(feed.confirmedHistoryConversationIds).toEqual(['filed']);
});

it.each<{ selection: Parameters<typeof readChatFeed>[2]; body: Record<string, unknown> }>([
	{ selection: {}, body: { top_level_only: true } },
	{ selection: { conversationId: 'c-1', id: 'root' }, body: { thread_id: 'root' } }
])(
	'asks to keep a cancelled refusal on both reads that report it as access evidence ($body)',
	async ({ selection, body }) => {
		const read = vi.fn<GatewayHttpTransport['read']>(async () => ({
			status: 200,
			body: { result: { conversations: [{ id: 'c-1' }] } }
		}));
		const submit = vi.fn<GatewayHttpTransport['submit']>(async () => ({
			status: 200,
			body: { result: { messages: [] } }
		}));
		const { signal } = new AbortController();
		await readChatFeed({ read, submit }, 'org-a', selection, signal);
		const retain = { retainRefusalOnCancel: true };
		expect(read.mock.calls).toEqual([
			['/api/v1/organizations/org-a/chat/conversations', signal, retain]
		]);
		expect(submit.mock.calls).toEqual([
			[
				'/api/v1/organizations/org-a/chat/messages/list',
				{ conversation: 'c-1', limit: 30, ...body },
				signal,
				retain
			]
		]);
	}
);

it('places each message in its Office thread: thread_id wins over reply_to', async () => {
	const messages = [
		{ id: 'root', thread_id: 'root' },
		// Not written by the Office, but its thread_id still names the message's own thread.
		{ id: 'own-thread', thread_id: 'own-thread', reply_to: 'root' },
		{ id: 'nested', thread_id: 'root', reply_to: 'reply' },
		{ id: 'reply-without-thread-id', reply_to: 'root' },
		{ id: 'blank-thread', thread_id: '', reply_to: 'root' },
		{ id: 'unknown-field', thread_root_id: 'root' }
	].map((message) => ({ ...message, conversation_id: 'c-1' }));
	const feed = await readChatFeed(
		{
			read: async () => ({ status: 200, body: { result: { conversations: [{ id: 'c-1' }] } } }),
			submit: async () => ({ status: 200, body: { result: { messages } } })
		},
		'org-a',
		{}
	);
	expect(Object.fromEntries(feed.messages.map((m) => [m.id, m.threadRootId]))).toEqual({
		root: undefined,
		'own-thread': undefined,
		nested: 'root',
		'reply-without-thread-id': 'root',
		'blank-thread': 'root',
		'unknown-field': undefined
	});
});

it('preserves empty string body for attachment-only messages while keeping omitted body undefined', async () => {
	const attachment = {
		id: 'att-1',
		filename: 'spec.png',
		mime_type: 'image/png',
		byte_count: 128
	};
	const feed = await readChatFeed(
		{
			read: async () => ({ status: 200, body: { result: { conversations: [{ id: 'c-1' }] } } }),
			submit: async () => ({
				status: 200,
				body: {
					result: {
						messages: [
							{ id: 'att-only', conversation_id: 'c-1', body: '', attachments: [attachment] },
							{ id: 'redacted', conversation_id: 'c-1' }
						]
					}
				}
			})
		},
		'org-a',
		{}
	);
	const byId = new Map(feed.messages.map((m) => [m.id, m]));
	expect(byId.get('att-only')?.body).toBe('');
	expect(byId.get('att-only')?.attachments).toHaveLength(1);
	expect(byId.get('redacted')?.body).toBeUndefined();
});
