import { expect, it, vi } from 'vitest';
import type { GatewayReply } from '$lib/platform/http/gateway-errors';
import { createHttpInboxApi } from './http-api';

const MAPPED_MESSAGE = {
	id: 'snoozed-msg',
	state: 'snoozed',
	conversation_id: 'conv',
	attachments: [
		{ id: 'snoozed-file', filename: 'notes.txt', mime_type: 'text/plain', byte_count: 21 }
	]
};

const SNAPSHOT = 'a'.repeat(64);
const ok = (result: unknown): GatewayReply => ({ status: 200, body: { result } });
const open = {
	ref: 'hq:msg:already-projected',
	source: 'mailbox',
	summary: 'Message already returned by unified Inbox'
};
const nonChat = {
	ref: 'hq:review:r1',
	source: 'reviews',
	summary: 'A separate source',
	state: 'snoozed'
};

function fixture(...responses: GatewayReply[]) {
	const submit = vi.fn<() => Promise<GatewayReply>>();
	for (const response of responses) submit.mockResolvedValueOnce(response);
	const api = createHttpInboxApi({
		http: {
			read: async () => ok({ items: [open, nonChat], degraded: [] }),
			submit
		}
	});
	return { api, submit, onOpen: vi.fn(), onSnoozed: vi.fn() };
}

it('reports separate coverage from raw IDs even if a unified item prevents a duplicate projection', async () => {
	const { api, onOpen, onSnoozed } = fixture(
		ok({
			items: [MAPPED_MESSAGE, { id: 'already-projected', state: 'snoozed' }],
			snoozed_snapshot: SNAPSHOT
		})
	);
	const items = await api.list('org', undefined, onOpen, onSnoozed);
	expect(onOpen).toHaveBeenCalledWith({ references: [open.ref, nonChat.ref] });
	expect(onSnoozed).toHaveBeenCalledWith({
		messageIds: ['snoozed-msg', 'already-projected'],
		complete: true
	});
	expect(items).toHaveLength(3);
	expect(items.find((item) => item.id === nonChat.ref)).not.toHaveProperty('snoozedChatMessageId');
	expect(items.find((item) => item.id === open.ref)).not.toHaveProperty('snoozedChatMessageId');
	expect(items.find((item) => item.id === 'chat:msg:snoozed-msg')).toMatchObject({
		snoozedChatMessageId: 'snoozed-msg',
		attachments: [{ id: 'snoozed-file' }]
	});
});

it('reports an empty authoritative Snoozed listing when the first page is empty', async () => {
	const { api, onSnoozed } = fixture(ok({ items: [], snoozed_snapshot: SNAPSHOT }));
	await api.list('org', undefined, undefined, onSnoozed);
	expect(onSnoozed).toHaveBeenCalledWith({ messageIds: [], complete: true });
});

it.each([
	['failed', { status: 503, body: { error: { code: 'unavailable' } } }],
	['not found', { status: 404, body: {} }],
	['unsupported', { status: 501, body: {} }],
	['invalid items', ok({ items: null, snoozed_snapshot: SNAPSHOT })],
	['malformed cursor', ok({ items: [], next_cursor: '10', snoozed_snapshot: SNAPSHOT })],
	['malformed raw record', ok({ items: [{ state: 'snoozed' }], snoozed_snapshot: SNAPSHOT })],
	['wrong state', ok({ items: [{ id: 'msg', state: 'read' }], snoozed_snapshot: SNAPSHOT })],
	['degraded', ok({ items: [], degraded: ['mailbox'], snoozed_snapshot: SNAPSHOT })]
])('withholds Snoozed coverage when the first read is %s', async (_label, reply) => {
	const { api, onOpen, onSnoozed } = fixture(reply);
	await api.list('org', undefined, onOpen, onSnoozed);
	expect(onOpen).toHaveBeenCalledWith({ references: [open.ref, nonChat.ref] });
	expect(onSnoozed).toHaveBeenCalledExactlyOnceWith(undefined);
});

it('keeps paginated results without inferring absence from mutable Office offsets', async () => {
	const { api, submit, onSnoozed } = fixture(
		ok({ items: [MAPPED_MESSAGE], next_cursor: 1 }),
		ok({ items: [{ id: 'last-page', state: 'snoozed' }] })
	);
	const items = await api.list('org', undefined, undefined, onSnoozed);
	expect(submit).toHaveBeenCalledTimes(2);
	expect(items.map((item) => item.snoozedChatMessageId).filter(Boolean)).toEqual([
		'snoozed-msg',
		'last-page'
	]);
	expect(onSnoozed).toHaveBeenCalledExactlyOnceWith({
		messageIds: ['snoozed-msg', 'last-page'],
		complete: false
	});
});

it('preserves partial positive coverage when a later page fails', async () => {
	const { api, onSnoozed } = fixture(ok({ items: [MAPPED_MESSAGE], next_cursor: 1 }), {
		status: 503,
		body: { error: { code: 'unavailable' } }
	});
	await api.list('org', undefined, undefined, onSnoozed);
	expect(onSnoozed).toHaveBeenCalledExactlyOnceWith({
		messageIds: ['snoozed-msg'],
		complete: false
	});
});

it('withholds coverage when the adapter reaches its page cap', async () => {
	const pages = Array.from({ length: 20 }, (_, page) => ok({ items: [], next_cursor: page + 1 }));
	const { api, submit, onSnoozed } = fixture(...pages);
	await api.list('org', undefined, undefined, onSnoozed);
	expect(submit).toHaveBeenCalledTimes(20);
	expect(onSnoozed).toHaveBeenCalledExactlyOnceWith(undefined);
	expect(api.snoozedError?.('org')).toContain('first 2,000 snoozed items');
});
