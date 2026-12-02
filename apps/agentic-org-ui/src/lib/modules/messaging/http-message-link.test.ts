import { expect, it, vi } from 'vitest';
import { resolveChatMessageLink } from './http-message-link';

const signal = () => new AbortController().signal;
const ok = (result: unknown) => ({ status: 200, body: { result } });

it('resolves an authorized root without paging its conversation', async () => {
	const submit = vi.fn().mockResolvedValue(
		ok({
			conversation_id: 'chosen',
			messages: [{ id: 'later-reply', thread_id: 'root', conversation_id: 'chosen' }]
		})
	);
	await expect(resolveChatMessageLink({ submit }, 'org', 'root', signal())).resolves.toEqual({
		conversationId: 'chosen',
		rootId: 'root',
		messageId: 'root'
	});
	expect(submit).toHaveBeenCalledExactlyOnceWith(
		'/api/v1/organizations/org/chat/messages/list',
		{ thread_id: 'root', limit: 1, headers_only: true },
		expect.any(AbortSignal),
		undefined
	);
});

it('places probed rows with the shared Office thread rule', async () => {
	const submit = vi.fn().mockResolvedValue(
		ok({
			conversation_id: 'chosen',
			messages: [{ id: 'reply-without-thread-id', reply_to: 'root', conversation_id: 'chosen' }]
		})
	);
	await expect(resolveChatMessageLink({ submit }, 'org', 'root', signal())).resolves.toEqual({
		conversationId: 'chosen',
		rootId: 'root',
		messageId: 'root'
	});
	expect(submit).toHaveBeenCalledOnce();
});

it('finds an older nested reply by paging only its authorized conversation headers', async () => {
	const submit = vi
		.fn()
		.mockResolvedValueOnce(ok({ conversation_id: 'chosen', messages: [] }))
		.mockResolvedValueOnce(
			ok({ conversation_id: 'chosen', messages: [{ id: 'newer' }], next_cursor: 90 })
		)
		.mockResolvedValueOnce(
			ok({
				conversation_id: 'chosen',
				messages: [
					{ id: 'nested', thread_id: 'root', reply_to: 'parent', conversation_id: 'chosen' }
				]
			})
		);
	await expect(resolveChatMessageLink({ submit }, 'org', 'nested', signal())).resolves.toEqual({
		conversationId: 'chosen',
		rootId: 'root',
		messageId: 'nested'
	});
	// Only the conversation pages report a refusal as a denial, so only they keep one after a cancel.
	const retain = { retainRefusalOnCancel: true };
	expect(submit.mock.calls.map((call) => [call[1], call[3]])).toEqual([
		[{ thread_id: 'nested', limit: 1, headers_only: true }, undefined],
		[{ conversation: 'chosen', limit: 100, headers_only: true }, retain],
		[{ conversation: 'chosen', cursor: 90, limit: 100, headers_only: true }, retain]
	]);
});

it.each([403, 404])('stops at a %i without reading other conversations', async (status) => {
	const submit = vi.fn().mockResolvedValue({ status, body: {} });
	const denied = vi.fn();
	await expect(
		resolveChatMessageLink({ submit }, 'org', 'hidden', signal(), denied)
	).resolves.toBeUndefined();
	expect(denied).not.toHaveBeenCalled();
	expect(submit).toHaveBeenCalledTimes(1);
});

it('fences a cancelled route and refuses unrelated history returned by the Office', async () => {
	const abort = new AbortController();
	const submit = vi
		.fn()
		.mockResolvedValueOnce(ok({ conversation_id: 'chosen', messages: [] }))
		.mockImplementationOnce(async () => {
			abort.abort();
			return ok({ conversation_id: 'chosen', messages: [{ id: 'target' }] });
		})
		.mockResolvedValueOnce(ok({ conversation_id: 'chosen', messages: [] }))
		.mockResolvedValueOnce(ok({ conversation_id: 'other', messages: [{ id: 'target' }] }));
	await expect(
		resolveChatMessageLink({ submit }, 'org', 'target', abort.signal)
	).rejects.toHaveProperty('name', 'AbortError');
	await expect(resolveChatMessageLink({ submit }, 'org', 'target', signal())).rejects.toThrow(
		'Could not open this message'
	);
});
