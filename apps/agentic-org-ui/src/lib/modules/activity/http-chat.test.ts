import { expect, it, vi } from 'vitest';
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
					: { status: 200, body: { ok: true, result: { messages: [{ id: 'root' }] } } };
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
		valid: [{ id: 'legacy' }],
		malformed: [null],
		mixed: [{ id: 'usable', conversation_id: 'mixed' }, {}],
		mismatch: [{ id: 'wrong', conversation_id: 'other' }],
		invalidBinding: [{ id: 'displayable', conversation_id: 123 }],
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
	expect(feed.messages.map(({ id }) => id)).toEqual(['legacy', 'usable', 'displayable']);
});
