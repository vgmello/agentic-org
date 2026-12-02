import { expect, it } from 'vitest';
import { chatThreadRootId } from './proto-chat';

it.each([
	['a thread root', { id: 'root', thread_id: 'root' }, undefined],
	['a reply', { id: 'reply', thread_id: 'root', reply_to: 'root' }, 'root'],
	[
		'a nested reply filed under its thread',
		{ id: 'nested', thread_id: 'root', reply_to: 'reply' },
		'root'
	],
	// Both fields present: thread_id names the message's own thread, so reply_to cannot make it a reply.
	[
		'a root that also names a reply_to',
		{ id: 'root', thread_id: 'root', reply_to: 'other' },
		undefined
	],
	['a reply without thread_id', { id: 'reply', reply_to: 'root' }, 'root'],
	['an empty thread_id', { id: 'reply', thread_id: '', reply_to: 'root' }, 'root'],
	['a message replying to itself', { id: 'self', reply_to: 'self' }, undefined],
	['non-string fields', { id: 'odd', thread_id: 7, reply_to: null }, undefined],
	['a field the Office does not send', { id: 'other', thread_root_id: 'root' }, undefined]
])('places %s in the Office thread its thread_id names', (_case, message, root) => {
	expect(chatThreadRootId(message)).toBe(root);
});
