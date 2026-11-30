import { expect, it } from 'vitest';
import { readChatFeed } from './http-chat';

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
	expect(feed.deniedConversationIds).toEqual(['missing', 'forbidden']);
	expect(feed.messages.map(({ id }) => id)).toEqual(['root']);
});
