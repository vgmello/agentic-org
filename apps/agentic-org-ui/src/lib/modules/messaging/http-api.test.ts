import { describe, expect, it, vi } from 'vitest';
import type { GatewayHttpTransport, GatewayReply } from '$lib/platform/http/gateway-errors';
import { chatApi as reexportedChatApi } from '$lib/modules/chat/api';
import { createJsonHttp } from '$lib/platform/http/json-http';
import { createSessionJsonRequests } from '$lib/platform/auth/session-http-helpers';
import { chatApi as messagingChatApi } from './api';
import { ConversationAccessFence } from './conversation-access-fence';
import { createHttpChatApi } from './http-api';

const ORG = '0193a5c0-0000-7000-8000-000000000001';
const BASE = `/api/v1/organizations/${ORG}/chat`;

function ok(result: unknown): GatewayReply {
	return { status: 200, body: { ok: true, result } };
}

function makeHttp(
	reads: Record<string, GatewayReply>,
	submits: Record<string, (body: unknown) => GatewayReply>
): GatewayHttpTransport & {
	readCalls: string[];
	submitCalls: { path: string; body: unknown }[];
} {
	const readCalls: string[] = [];
	const submitCalls: { path: string; body: unknown }[] = [];
	return {
		readCalls,
		submitCalls,
		async read(path) {
			readCalls.push(path);
			return (
				reads[path] ?? {
					status: 404,
					body: { ok: false, error: { code: 'not_found', message: 'Not found' } }
				}
			);
		},
		async submit(path, body) {
			submitCalls.push({ path, body });
			const handler = submits[path];
			if (!handler) {
				return {
					status: 404,
					body: { ok: false, error: { code: 'not_found', message: 'Not found' } }
				};
			}
			return handler(body);
		}
	};
}

describe('createHttpChatApi (real Rust BFF wire shapes)', () => {
	it('shares a single chatApi singleton between chat and messaging modules', () => {
		expect(reexportedChatApi).toBe(messagingChatApi);
	});

	it('pages for the canonical linked root, retaining only that authorized thread and the recent snapshot', async () => {
		const linked = { conversationId: 'c-general', rootId: 'm-old' };
		const wire = (id: string, threadId: string, conversation = 'c-general') => ({
			id,
			conversation_id: conversation,
			thread_id: threadId,
			body: id
		});
		const http = makeHttp(
			{
				[`${BASE}/conversations`]: ok({
					conversations: [{ id: 'c-general', kind: 'channel', name: 'general', is_member: true }]
				}),
				[`${BASE}/channels`]: ok({ channels: [] })
			},
			{
				[`${BASE}/messages/list`]: (body) => {
					const { thread_id, cursor } = body as { thread_id?: string; cursor?: number };
					if (!thread_id) return ok({ messages: [wire('m-recent', 'm-recent')] });
					if (cursor === 90) return ok({ messages: [wire('m-old', 'm-old')] });
					return ok({
						messages: [
							wire('m-reply', 'm-old'),
							wire('m-other', 'm-other'),
							wire('m-foreign', 'm-old', 'c-other')
						],
						next_cursor: 90
					});
				}
			}
		);
		const api = createHttpChatApi({ http });
		const snap = await api.snapshot(ORG, undefined, linked);
		expect(http.submitCalls.map(({ body }) => body)).toEqual([
			{ conversation: 'c-general', limit: 100 },
			{ conversation: 'c-general', thread_id: 'm-old', limit: 100 },
			{ conversation: 'c-general', thread_id: 'm-old', limit: 100, cursor: 90 }
		]);
		expect(snap.state.messages.map(({ id }) => id)).toEqual(['m-old', 'm-reply', 'm-recent']);
		http.submitCalls.length = 0;
		await api.snapshot(ORG, undefined, { ...linked, conversationId: 'c-unjoined' });
		expect(http.submitCalls.map(({ body }) => body)).toEqual([
			{ conversation: 'c-general', limit: 100 }
		]);
	});

	it('recognizes a linked root by its own thread_id even when it also names a reply_to', async () => {
		const message = (id: string, fields: Record<string, string>) => ({
			id,
			conversation_id: 'c',
			body: id,
			...fields
		});
		const http = makeHttp(
			{ [`${BASE}/conversations`]: ok({ conversations: [{ id: 'c' }] }) },
			{
				[`${BASE}/messages/list`]: (body) =>
					(body as { thread_id?: string }).thread_id
						? ok({
								messages: [
									message('reply', { thread_id: 'root', reply_to: 'root' }),
									// Office contract: thread_id names the thread; reply_to only the replied-to message.
									message('root', { thread_id: 'root', reply_to: 'elsewhere' }),
									message('reply-without-thread-id', { reply_to: 'root' })
								]
							})
						: ok({ messages: [message('recent', {})] })
			}
		);
		const snap = await createHttpChatApi({ http }).snapshot(ORG, undefined, {
			conversationId: 'c',
			rootId: 'root'
		});
		expect(snap.state.messages.map((m) => [m.id, m.thread_root_id])).toEqual([
			['root', undefined],
			['reply', 'root'],
			['reply-without-thread-id', 'root'],
			['recent', undefined]
		]);
	});

	it('asks to keep a cancelled refusal only on the reads that report it as a denial', async () => {
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path.endsWith('/conversations') ? ok({ conversations: [{ id: 'c' }] }) : ok({ channels: [] })
		);
		const submit = vi.fn<GatewayHttpTransport['submit']>(async (path, body) => {
			const { thread_id, headers_only } = body as { thread_id?: string; headers_only?: true };
			if (!path.endsWith('/messages/list')) return ok({ id: 'sent', conversation_id: 'c' });
			if (headers_only && thread_id) return ok({ conversation_id: 'c', messages: [] });
			if (headers_only) return ok({ conversation_id: 'c', messages: [{ id: 'link' }] });
			return ok({ messages: thread_id ? [{ id: 'root', conversation_id: 'c' }] : [] });
		});
		const api = createHttpChatApi({ http: { read, submit } });
		const { signal } = new AbortController();
		await api.snapshot(ORG, signal, { conversationId: 'c', rootId: 'root' });
		await api.resolveMessageLink(ORG, 'link', signal);
		await api.command(ORG, {
			method: 'msg.send',
			change_id: 'change-1',
			conversation_id: 'c',
			kind: 'msg',
			body: 'Hello'
		});
		const retain = { retainRefusalOnCancel: true };
		expect(read.mock.calls.map(([path, , options]) => [path, options])).toEqual([
			[`${BASE}/conversations`, retain],
			[`${BASE}/channels`, undefined]
		]);
		expect(submit.mock.calls.map(([path, body, , options]) => [path, body, options])).toEqual([
			[`${BASE}/messages/list`, { conversation: 'c', limit: 100 }, retain],
			[`${BASE}/messages/list`, { conversation: 'c', thread_id: 'root', limit: 100 }, retain],
			[`${BASE}/messages/list`, { thread_id: 'link', limit: 1, headers_only: true }, undefined],
			[`${BASE}/messages/list`, { conversation: 'c', limit: 100, headers_only: true }, retain],
			[`${BASE}/messages`, expect.objectContaining({ body: 'Hello' }), undefined]
		]);
	});

	it.each([403, 404])(
		'withdraws only the conversation denied by the message read (%s)',
		async (status) => {
			const http = makeHttp(
				{
					[`${BASE}/conversations`]: ok({ conversations: [{ id: 'denied' }, { id: 'retained' }] })
				},
				{
					[`${BASE}/messages/list`]: (body) =>
						(body as { conversation: string }).conversation === 'denied'
							? { status, body: {} }
							: ok({
									messages: [{ id: 'visible', conversation_id: 'retained', body: 'Still visible' }]
								})
				}
			);
			const api = createHttpChatApi({ http });
			const denied = vi.fn();
			const result = await api.snapshot(
				ORG,
				undefined,
				{ conversationId: 'denied', rootId: 'old' },
				denied
			);
			expect(denied).toHaveBeenCalledExactlyOnceWith('denied');
			expect(result.state.conversations.map(({ id }) => id)).toEqual(['retained']);
			expect(result.state.messages.map(({ id }) => id)).toEqual(['visible']);
			expect(result.linkedThreadError).toBeUndefined();
			expect(http.submitCalls).toHaveLength(2);
		}
	);

	it.each(['service unavailable', 'transport failure', 'absent'] as const)(
		'distinguishes a supplemental linked read that is %s',
		async (result) => {
			const link = { conversationId: 'channel', rootId: 'old' };
			const http = makeHttp(
				{ [`${BASE}/conversations`]: ok({ conversations: [{ id: 'channel' }] }) },
				{
					[`${BASE}/messages/list`]: (body) => {
						if (!(body as { thread_id?: string }).thread_id)
							return ok({ messages: [{ id: 'recent', conversation_id: 'channel' }] });
						if (result === 'transport failure') throw new Error('offline');
						return result === 'absent' ? ok({ messages: [] }) : { status: 503, body: {} };
					}
				}
			);
			const snapshot = await createHttpChatApi({ http }).snapshot(ORG, undefined, link);
			expect(snapshot.state.messages.map(({ id }) => id)).toEqual(['recent']);
			expect(snapshot.linkedThreadError).toEqual(
				result === 'absent'
					? undefined
					: {
							...link,
							message: 'The linked thread could not be loaded.'
						}
			);
		}
	);

	it('retains the requested older reply, root, and newest page without carrying intervening replies', async () => {
		const link = { conversationId: 'channel', rootId: 'root', messageId: 'permalink' };
		const reply = (id: string, conversation = 'channel') => ({
			id,
			conversation_id: conversation,
			thread_id: 'root',
			body: id
		});
		const http = makeHttp(
			{ [`${BASE}/conversations`]: ok({ conversations: [{ id: 'channel' }] }) },
			{
				[`${BASE}/messages/list`]: (body) => {
					const { thread_id, cursor } = body as { thread_id?: string; cursor?: number };
					if (!thread_id) return ok({ messages: [{ id: 'recent', conversation_id: 'channel' }] });
					if (cursor === 50) return ok({ messages: [reply('ignored-old'), reply('root')] });
					if (cursor === 75)
						return ok({
							messages: [reply('ignored-middle'), reply('permalink')],
							next_cursor: 50
						});
					return ok({
						messages: [reply('permalink', 'foreign'), reply('newest')],
						next_cursor: 75
					});
				}
			}
		);
		const snapshot = await createHttpChatApi({ http }).snapshot(ORG, undefined, link);
		expect(snapshot.state.messages.map(({ id }) => id)).toEqual([
			'root',
			'permalink',
			'newest',
			'recent'
		]);
		expect(http.submitCalls).toHaveLength(4);
	});

	it('withdraws a known listing omission before an unrelated history failure', async () => {
		const call = `${BASE}/conversations`;
		const retained = { id: 'retained', kind: 'channel' };
		const reads = {
			[call]: ok({ conversations: [{ id: 'revoked', kind: 'group_dm' }, retained] })
		};
		let failHistory = false;
		const http = makeHttp(reads, {
			[`${BASE}/messages/list`]: (body) => {
				const { conversation } = body as { conversation: string };
				return failHistory && conversation === 'retained'
					? {
							status: 503,
							body: { error: { code: 'unavailable', message: 'Independent read failed.' } }
						}
					: ok({ messages: [{ id: conversation, conversation_id: conversation }] });
			}
		});
		const api = createHttpChatApi({ http });
		const loaded = await api.snapshot(ORG);
		reads[call] = ok({ conversations: [retained] });
		// Delivery reconciliation can observe the omission before the mounted Chat refresh.
		await api.status(ORG, 'unknown-change');
		failHistory = true;
		const denied = vi.fn();
		const snapshot = await api.snapshot(
			ORG,
			undefined,
			{ conversationId: 'revoked', rootId: 'revoked' },
			denied,
			loaded.listedConversationIds
		);
		expect(denied).toHaveBeenCalledExactlyOnceWith('revoked');
		expect(http.submitCalls.at(-1)?.body).toMatchObject({ conversation: 'retained' });
		expect(snapshot.state.conversations.map(({ id }) => id)).toEqual(['retained']);
		expect(snapshot.historyErrors).toEqual({ retained: 'Independent read failed.' });
		expect(snapshot.linkedThreadError).toBeUndefined();
	});

	it('keeps listed conversations when the listing carries its feed positions', async () => {
		const listing = ok({
			conversations: [{ id: 'kept', kind: 'channel' }],
			org_position: { epoch: 1, seq: 4 },
			messaging_position: { incarnation: 'boot-1', seq: 2 }
		});
		const http = makeHttp(
			{ [`${BASE}/conversations`]: listing },
			{ [`${BASE}/messages/list`]: () => ok({ messages: [] }) }
		);
		const api = createHttpChatApi({ http });
		const loaded = await api.snapshot(ORG);
		const denied = vi.fn();
		const again = await api.snapshot(
			ORG,
			undefined,
			undefined,
			denied,
			loaded.listedConversationIds
		);
		expect(denied).not.toHaveBeenCalled();
		expect(again.state.conversations.map(({ id }) => id)).toEqual(['kept']);
	});

	it('applies a scoped 403 after a newer positive listing and fences its in-flight history', async () => {
		const refusal = Promise.withResolvers<GatewayReply>();
		const staleHistory = Promise.withResolvers<GatewayReply>();
		const selected = ok({ messages: [{ id: 'old', conversation_id: 'selected' }] });
		const independent = ok({ messages: [{ id: 'other', conversation_id: 'independent' }] });
		let selectedReads = 0;
		const submit = vi.fn<GatewayHttpTransport['submit']>((_path, body) => {
			if ((body as { conversation: string }).conversation === 'independent')
				return Promise.resolve(independent);
			selectedReads++;
			if (selectedReads === 2) return refusal.promise;
			if (selectedReads === 3) return staleHistory.promise;
			return Promise.resolve(selected);
		});
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'selected' }, { id: 'independent' }] })
						: ok({ channels: [] }),
				submit
			}
		});
		const loaded = await api.snapshot(ORG);
		const onDenied = vi.fn();
		const onWithdrawal = vi.fn();
		api.subscribeConversationDenials(ORG, onWithdrawal);
		const mounted = api.snapshot(
			ORG,
			undefined,
			{ conversationId: 'selected', rootId: 'old' },
			onDenied,
			loaded.listedConversationIds
		);
		await vi.waitFor(() => expect(selectedReads).toBe(2));
		const status = api.status(ORG, 'old');
		await vi.waitFor(() => expect(selectedReads).toBe(3));
		refusal.resolve({ status: 403, body: {} });
		staleHistory.resolve(selected);
		// The superseded mounted read restarts once and commits only the fresh authorized history.
		expect((await mounted).state.messages.map(({ id }) => id)).toEqual(['old', 'other']);
		expect(onDenied).toHaveBeenCalledExactlyOnceWith('selected');
		await expect(status).resolves.toEqual({ state: 'not_found' });
		expect(onWithdrawal).toHaveBeenCalledExactlyOnceWith('selected');
		const fresh = await api.snapshot(ORG);
		expect(fresh.state.messages.map(({ id }) => id)).toEqual(['old', 'other']);
	});

	it.each(['shell snapshot', 'delivery status'] as const)(
		'withdraws a late %s history 403 from every mounted reader in its organization',
		async (reader) => {
			const refusal = Promise.withResolvers<GatewayReply>();
			const selected = ok({ messages: [{ id: 'old', conversation_id: 'selected' }] });
			const independent = ok({ messages: [{ id: 'other', conversation_id: 'independent' }] });
			let selectedReads = 0;
			const api = createHttpChatApi({
				http: {
					read: async (path) =>
						path.endsWith('/conversations')
							? ok({ conversations: [{ id: 'selected' }, { id: 'independent' }] })
							: ok({ channels: [] }),
					submit: async (_path, body) => {
						if ((body as { conversation: string }).conversation === 'independent')
							return independent;
						selectedReads++;
						return selectedReads === 2 ? refusal.promise : selected;
					}
				}
			});
			const first = vi.fn();
			const second = vi.fn();
			const stopped = vi.fn();
			const otherOrg = vi.fn();
			api.subscribeConversationDenials(ORG, first);
			api.subscribeConversationDenials(ORG, second);
			const unsubscribe = api.subscribeConversationDenials(ORG, stopped);
			api.subscribeConversationDenials('other-org', otherOrg);
			await api.snapshot(ORG);
			const pending =
				reader === 'shell snapshot' ? api.snapshot(ORG) : api.status(ORG, 'unknown-change');
			await vi.waitFor(() => expect(selectedReads).toBe(2));
			const mounted = await api.snapshot(ORG);
			expect(mounted.state.messages.map(({ id }) => id)).toEqual(['old', 'other']);

			unsubscribe();
			refusal.resolve({ status: 403, body: {} });
			await expect(pending).resolves.toMatchObject(
				reader === 'shell snapshot'
					? { listedConversationIds: ['selected', 'independent'] }
					: { state: 'not_found' }
			);
			expect(first).toHaveBeenCalledExactlyOnceWith('selected');
			expect(second).toHaveBeenCalledExactlyOnceWith('selected');
			expect(stopped).not.toHaveBeenCalled();
			expect(otherOrg).not.toHaveBeenCalled();

			const recovered = await api.snapshot(ORG);
			expect(recovered.state.messages.map(({ id }) => id)).toEqual(['old', 'other']);
			expect(first).toHaveBeenCalledTimes(1);
		}
	);

	it('publishes one withdrawal until a current snapshot commits authorized history', async () => {
		const selected = { id: 'selected', kind: 'channel' };
		const independent = { id: 'independent', kind: 'channel' };
		const messages = (id: string) => ok({ messages: [{ id, conversation_id: id }] });
		const reads = { [`${BASE}/conversations`]: ok({ conversations: [selected, independent] }) };
		let selectedStatus = 200;
		let independentStatus = 200;
		const http = makeHttp(reads, {
			[`${BASE}/messages/list`]: (body) => {
				const { conversation } = body as { conversation: string };
				const status = conversation === 'selected' ? selectedStatus : independentStatus;
				return status === 200 ? messages(conversation) : { status, body: {} };
			}
		});
		const api = createHttpChatApi({ http });
		const listener = vi.fn();
		const legacy = vi.fn();
		api.subscribeConversationDenials(ORG, listener);
		const previouslyVisible = (await api.snapshot(ORG)).listedConversationIds;
		const refresh = () => api.snapshot(ORG, undefined, undefined, legacy, previouslyVisible);

		selectedStatus = 403;
		await refresh();
		selectedStatus = 404;
		await refresh();
		reads[`${BASE}/conversations`] = ok({ conversations: [independent] });
		await refresh();
		await refresh();
		expect(listener).toHaveBeenCalledExactlyOnceWith('selected');
		expect(legacy.mock.calls).toEqual(Array.from({ length: 4 }, () => ['selected']));

		reads[`${BASE}/conversations`] = ok({ conversations: [selected, independent] });
		selectedStatus = 503;
		const stillDenied = await api.snapshot(ORG, undefined, {
			conversationId: 'selected',
			rootId: 'selected'
		});
		expect(stillDenied.state.conversations.map(({ id }) => id)).toEqual(['independent']);

		selectedStatus = 200;
		independentStatus = 503;
		await expect(api.snapshot(ORG)).rejects.toMatchObject({ code: 'unavailable' });
		selectedStatus = 403;
		independentStatus = 200;
		await api.snapshot(ORG);
		expect(listener).toHaveBeenCalledTimes(1);

		selectedStatus = 200;
		const recovered = await api.snapshot(ORG);
		expect(recovered.state.messages.map(({ id }) => id)).toEqual(['selected', 'independent']);
		selectedStatus = 404;
		await api.snapshot(ORG);
		expect(listener.mock.calls).toEqual([['selected'], ['selected']]);
	});

	it.each(['ordinary', 'supplemental'] as const)(
		'withdraws a received %s denial after the requesting snapshot is cancelled',
		async (kind) => {
			const refusal = Promise.withResolvers<GatewayReply>();
			const replacementHistory = Promise.withResolvers<GatewayReply>();
			const selected = ok({ messages: [{ id: 'old', conversation_id: 'selected' }] });
			const independent = ok({ messages: [{ id: 'other', conversation_id: 'independent' }] });
			let selectedReads = 0;
			const submit = vi.fn<GatewayHttpTransport['submit']>((_path, body) => {
				const { conversation, thread_id } = body as {
					conversation: string;
					thread_id?: string;
				};
				if (conversation === 'independent') return Promise.resolve(independent);
				selectedReads++;
				if (selectedReads === 2) {
					return kind === 'ordinary' ? refusal.promise : Promise.resolve(ok({ messages: [] }));
				}
				if (thread_id) return refusal.promise;
				if (selectedReads === (kind === 'ordinary' ? 3 : 4)) return replacementHistory.promise;
				return Promise.resolve(selected);
			});
			const api = createHttpChatApi({
				http: {
					read: async (path) =>
						path.endsWith('/conversations')
							? ok({ conversations: [{ id: 'selected' }, { id: 'independent' }] })
							: ok({ channels: [] }),
					submit
				}
			});
			const listener = vi.fn();
			const cancelledCallback = vi.fn();
			api.subscribeConversationDenials(ORG, listener);
			await api.snapshot(ORG);
			const abort = new AbortController();
			const old = api.snapshot(
				ORG,
				abort.signal,
				kind === 'supplemental' ? { conversationId: 'selected', rootId: 'old' } : undefined,
				cancelledCallback
			);
			await vi.waitFor(() => expect(selectedReads).toBe(kind === 'ordinary' ? 2 : 3));
			const replacement = api.snapshot(ORG);
			await vi.waitFor(() => expect(selectedReads).toBe(kind === 'ordinary' ? 3 : 4));
			refusal.resolve({ status: kind === 'ordinary' ? 403 : 404, body: {} });
			abort.abort();
			await expect(old).rejects.toHaveProperty('name', 'AbortError');
			expect(listener).toHaveBeenCalledExactlyOnceWith('selected');
			expect(cancelledCallback).not.toHaveBeenCalled();

			replacementHistory.resolve(selected);
			const loaded = await replacement;
			expect(loaded.state.messages.map(({ id }) => id)).toEqual(['other']);
			expect(listener).toHaveBeenCalledTimes(1);
		}
	);

	it.each([
		{ status: 403, retain: true, media: 'application/json', withdraw: true },
		{ status: 404, retain: true, media: 'application/json', withdraw: true },
		{ status: 200, retain: true, media: 'application/json', withdraw: false },
		{ status: 403, retain: false, media: 'application/json', withdraw: false },
		{ status: 403, retain: true, media: 'text/html', withdraw: false }
	])(
		'processes a received $status ($media, retain=$retain) when cancellation interrupts the body',
		async ({ status, retain, media, withdraw }) => {
			const readingBody = Promise.withResolvers<void>();
			const cancelBody = vi.fn();
			const controller = new AbortController();
			const send = createJsonHttp({
				origin: 'http://localhost:4173',
				timeoutMs: 2000,
				maxRequestBytes: 1000,
				maxResponseBytes: 1000,
				fetch: async () =>
					new Response(
						new ReadableStream(
							{
								pull: () => readingBody.resolve(),
								cancel: () => {
									cancelBody();
									if (media === 'text/html') controller.abort();
								}
							},
							{ highWaterMark: 0 }
						),
						{ status, headers: { 'Content-Type': media } }
					)
			});
			const { submit } = createSessionJsonRequests((request) =>
				send({ ...request, proof: 'opaque-proof' })
			);
			const api = createHttpChatApi({
				http: {
					read: async (path) =>
						path.endsWith('/conversations')
							? ok({ conversations: [{ id: 'selected' }] })
							: ok({ channels: [] }),
					submit: (path, body, signal, options) =>
						submit(path, body, signal, retain ? options : undefined)
				}
			});
			const listener = vi.fn();
			api.subscribeConversationDenials(ORG, listener);
			const pending = api.snapshot(ORG, controller.signal);
			const rejection = expect(pending).rejects.toHaveProperty('name', 'AbortError');
			if (media === 'application/json') {
				await readingBody.promise;
				controller.abort();
			}
			await rejection;
			expect(listener.mock.calls).toEqual(withdraw ? [['selected']] : []);
			expect(cancelBody).toHaveBeenCalledOnce();
		}
	);

	it.each([403, 404])(
		'retains a cancelled Chat inventory HTTP %s through the JSON transport',
		async (status) => {
			const readingBody = Promise.withResolvers<void>();
			const abort = new AbortController();
			let mode: 'visible' | 'refused' | 'unavailable' = 'visible';
			const send = createJsonHttp({
				origin: 'http://localhost:4173',
				timeoutMs: 2000,
				maxRequestBytes: 1000,
				maxResponseBytes: 1000,
				fetch: async () => {
					if (mode === 'visible')
						return Response.json(ok({ conversations: [{ id: 'mounted' }] }).body);
					if (mode === 'unavailable') return Response.json({}, { status: 503 });
					return new Response(
						new ReadableStream({ pull: () => readingBody.resolve() }, { highWaterMark: 0 }),
						{ status, headers: { 'Content-Type': 'application/json' } }
					);
				}
			});
			const { read } = createSessionJsonRequests((request) =>
				send({ ...request, proof: 'opaque-proof' })
			);
			const api = createHttpChatApi({
				http: {
					read: (path, signal, options) =>
						path.endsWith('/conversations')
							? read(path, signal, options)
							: Promise.resolve(ok({ channels: [] })),
					submit: async () => ok({ messages: [] })
				}
			});
			const listener = vi.fn();
			api.subscribeConversationDenials(ORG, listener);
			await api.snapshot(ORG);

			mode = 'refused';
			const denial = api.snapshot(ORG, abort.signal);
			const rejected = expect(denial).rejects.toHaveProperty('name', 'AbortError');
			await readingBody.promise;
			mode = 'unavailable';
			abort.abort();
			await expect(api.snapshot(ORG)).rejects.toMatchObject({ code: 'unavailable' });
			await rejected;
			expect(listener).toHaveBeenCalledExactlyOnceWith('mounted');
		}
	);

	it('keeps the previous withdrawal after a successful history response is cancelled', async () => {
		const history = Promise.withResolvers<GatewayReply>();
		const refusal = { status: 403, body: {} };
		const submit = vi
			.fn<GatewayHttpTransport['submit']>()
			.mockResolvedValueOnce(refusal)
			.mockReturnValueOnce(history.promise)
			.mockResolvedValueOnce(refusal);
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'selected' }] })
						: ok({ channels: [] }),
				submit
			}
		});
		const listener = vi.fn();
		api.subscribeConversationDenials(ORG, listener);
		await api.snapshot(ORG);
		const abort = new AbortController();
		const read = api.snapshot(ORG, abort.signal);
		await vi.waitFor(() => expect(submit).toHaveBeenCalledTimes(2));
		history.resolve(ok({ messages: [{ id: 'old', conversation_id: 'selected' }] }));
		abort.abort();
		await expect(read).rejects.toHaveProperty('name', 'AbortError');
		expect((await api.snapshot(ORG)).state.conversations).toEqual([]);
		expect(listener).toHaveBeenCalledExactlyOnceWith('selected');
	});

	it('withdraws cached Chat state when an authorized message-link probe is followed by a denial', async () => {
		let allowProbe = false;
		const http = makeHttp(
			{
				[`${BASE}/conversations`]: ok({
					conversations: [{ id: 'selected' }, { id: 'independent' }]
				})
			},
			{
				[`${BASE}/messages`]: (body) => {
					const { id, to } = body as { id: string; to: string };
					return ok({ id, conversation_id: to });
				},
				[`${BASE}/messages/list`]: (body) => {
					const { headers_only, thread_id, conversation } = body as {
						headers_only?: boolean;
						thread_id?: string;
						conversation?: string;
					};
					if (!headers_only) return ok({ messages: [] });
					if (thread_id && allowProbe) {
						return ok({ conversation_id: 'selected', messages: [] });
					}
					if (conversation === 'selected') return { status: 404, body: {} };
					return { status: 403, body: {} };
				}
			}
		);
		const api = createHttpChatApi({ http });
		const listener = vi.fn();
		const unrelated = vi.fn();
		api.subscribeConversationDenials(ORG, listener);
		api.subscribeConversationDenials('other-org', unrelated);
		await api.snapshot(ORG);
		for (const id of ['selected', 'independent']) {
			await api.command(ORG, {
				method: 'msg.send',
				change_id: `sent-${id}`,
				conversation_id: id,
				kind: 'msg',
				body: id
			});
		}
		const signal = new AbortController().signal;
		await expect(api.resolveMessageLink(ORG, 'older-reply', signal)).resolves.toBeUndefined();
		expect(listener).not.toHaveBeenCalled();
		await expect(api.status(ORG, 'sent-selected')).resolves.toMatchObject({ state: 'applied' });

		allowProbe = true;
		await expect(api.resolveMessageLink(ORG, 'older-reply', signal)).resolves.toBeUndefined();
		expect(listener).toHaveBeenCalledExactlyOnceWith('selected');
		expect(unrelated).not.toHaveBeenCalled();
		await expect(api.status(ORG, 'sent-selected')).resolves.toEqual({ state: 'not_found' });
		await expect(api.status(ORG, 'sent-independent')).resolves.toMatchObject({ state: 'applied' });
	});

	it.each(['cancelled current route', 'previous session'] as const)(
		'handles a received message-link denial from a %s',
		async (owner) => {
			let generation = 1;
			const pendingHeaders = Promise.withResolvers<GatewayReply>();
			const submit = vi.fn<GatewayHttpTransport['submit']>((_path, body) => {
				const { thread_id } = body as { thread_id?: string };
				return thread_id
					? Promise.resolve(ok({ conversation_id: 'selected', messages: [] }))
					: pendingHeaders.promise;
			});
			const api = createHttpChatApi({
				sessionGeneration: () => generation,
				http: { read: async () => ok({}), submit }
			});
			const first = vi.fn();
			api.subscribeConversationDenials(ORG, first);
			const abort = new AbortController();
			const link = api.resolveMessageLink(ORG, 'older-reply', abort.signal);
			await vi.waitFor(() => expect(submit).toHaveBeenCalledTimes(2));

			const second = vi.fn();
			if (owner === 'previous session') {
				generation++;
				api.subscribeConversationDenials(ORG, second);
			}
			pendingHeaders.resolve({ status: 403, body: {} });
			abort.abort();
			if (owner === 'cancelled current route') {
				await expect(link).rejects.toHaveProperty('name', 'AbortError');
				expect(first).toHaveBeenCalledExactlyOnceWith('selected');
			} else {
				await expect(link).rejects.toMatchObject({ code: 'unavailable' });
				expect(first).not.toHaveBeenCalled();
				expect(second).not.toHaveBeenCalled();
			}
		}
	);

	it('ignores a delivery denial from a previous session in the same organization', async () => {
		let generation = 1;
		let organizationReads = 0;
		let deny = false;
		const refusal = Promise.withResolvers<GatewayReply>();
		const authorized = ok({ messages: [{ id: 'visible', conversation_id: 'same' }] });
		const api = createHttpChatApi({
			sessionGeneration: () => generation,
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'same' }] })
						: ok({ channels: [] }),
				submit: async () => {
					organizationReads++;
					if (organizationReads === 1) return refusal.promise;
					return deny ? { status: 404, body: {} } : authorized;
				}
			}
		});
		const oldListener = vi.fn();
		const stopOld = api.subscribeConversationDenials(ORG, oldListener);
		const oldStatus = api.status(ORG, 'old');
		await vi.waitFor(() => expect(organizationReads).toBe(1));

		generation++;
		const listener = vi.fn();
		api.subscribeConversationDenials(ORG, listener);
		await expect(api.status(ORG, 'visible')).resolves.toMatchObject({ state: 'applied' });
		refusal.resolve({ status: 403, body: {} });
		await expect(oldStatus).rejects.toMatchObject({ code: 'unavailable' });
		expect(oldListener).not.toHaveBeenCalled();
		expect(listener).not.toHaveBeenCalled();

		deny = true;
		await expect(api.status(ORG, 'visible')).resolves.toEqual({ state: 'not_found' });
		expect(listener).toHaveBeenCalledExactlyOnceWith('same');
		expect(oldListener).not.toHaveBeenCalled();
		stopOld();
	});

	it('restarts a mounted listing refresh once when an overlapping status read supersedes it', async () => {
		const complete = ok({ conversations: [{ id: 'known', kind: 'group_dm' }] });
		const delayed = Promise.withResolvers<GatewayReply>();
		const read = vi.fn<GatewayHttpTransport['read']>();
		read.mockImplementation((path) =>
			Promise.resolve(path.endsWith('/conversations') ? complete : ok({ channels: [] }))
		);
		const api = createHttpChatApi({
			http: { read, submit: async () => ok({ messages: [] }) }
		});
		const subscriber = vi.fn();
		api.subscribeConversationDenials(ORG, subscriber);
		const loaded = await api.snapshot(ORG);
		read.mockImplementation((path) =>
			Promise.resolve(
				path.endsWith('/conversations') ? ok({ conversations: [] }) : ok({ channels: [] })
			)
		);
		read.mockReturnValueOnce(delayed.promise);
		const denied = vi.fn();
		const mounted = api.snapshot(
			ORG,
			undefined,
			{ conversationId: 'known', rootId: 'old' },
			denied,
			loaded.listedConversationIds
		);
		await api.status(ORG, 'unknown-change');
		delayed.resolve(complete);
		await expect(mounted).resolves.toMatchObject({
			listedConversationIds: [],
			state: { conversations: [] }
		});
		expect(denied).toHaveBeenCalledExactlyOnceWith('known');
		expect(subscriber).toHaveBeenCalledExactlyOnceWith('known');
	});

	it('resolves readers that supersede each other without cascading restarts', async () => {
		const histories: PromiseWithResolvers<GatewayReply>[] = [];
		const read = vi.fn<GatewayHttpTransport['read']>(async (path) =>
			path.endsWith('/conversations') ? ok({ conversations: [{ id: 'c' }] }) : ok({ channels: [] })
		);
		const submit = vi.fn<GatewayHttpTransport['submit']>(() => {
			const history = Promise.withResolvers<GatewayReply>();
			histories.push(history);
			return history.promise;
		});
		const api = createHttpChatApi({ http: { read, submit } });
		const page = ok({ messages: [{ id: 'm1', conversation_id: 'c' }] });
		const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
		const first = api.snapshot(ORG);
		await vi.waitFor(() => expect(histories).toHaveLength(1));
		const second = api.snapshot(ORG);
		await vi.waitFor(() => expect(histories).toHaveLength(2));
		// The second listing supersedes the first, which restarts.
		histories[0].resolve(page);
		await vi.waitFor(() => expect(histories).toHaveLength(3));
		// The restart must not supersede the second read, nor the second the restart.
		histories[1].resolve(page);
		await settle();
		for (const history of histories.slice(2)) {
			history.resolve(page);
			await settle();
		}
		for (const reader of [first, second])
			await expect(reader).resolves.toMatchObject({ state: { messages: [{ id: 'm1' }] } });
		expect(submit).toHaveBeenCalledTimes(3);
		expect(read.mock.calls.filter(([path]) => path.endsWith('/conversations'))).toHaveLength(3);
	});

	it.each([403, 404])('withdraws the inventory on a late HTTP %s refusal', async (status) => {
		const call = `${BASE}/conversations`;
		const visible = ok({ conversations: [{ id: 'known', kind: 'group_dm' }] });
		const http = makeHttp(
			{ [call]: visible },
			{
				[`${BASE}/messages/list`]: () => ok({ messages: [{ id: 'm1', conversation_id: 'known' }] })
			}
		);
		const api = createHttpChatApi({ http });
		const read = vi.spyOn(http, 'read');
		const subscriber = vi.fn();
		const unrelated = vi.fn();
		api.subscribeConversationDenials(ORG, subscriber);
		api.subscribeConversationDenials('other-org', unrelated);
		const older = Promise.withResolvers<GatewayReply>();
		const pending = Promise.withResolvers<GatewayReply>();
		const denied = vi.fn();
		read.mockReturnValueOnce(older.promise);
		const refusal = api.snapshot(ORG, undefined, undefined, denied, ['mounted']);
		expect((await api.snapshot(ORG)).state.messages.map(({ id }) => id)).toEqual(['m1']);
		read.mockReturnValueOnce(pending.promise);
		const grant = api.snapshot(ORG);
		const granted = expect(grant).resolves.toMatchObject({ state: { messages: [{ id: 'm1' }] } });

		older.resolve({ status, body: {} });
		await expect(refusal).rejects.toMatchObject({ source: 'api' });
		expect(denied.mock.calls).toEqual([['known'], ['mounted']]);
		expect(subscriber.mock.calls).toEqual(denied.mock.calls);
		expect(unrelated).not.toHaveBeenCalled();
		pending.resolve(visible);
		await granted;
		expect((await api.snapshot(ORG)).state.messages.map(({ id }) => id)).toEqual(['m1']);
	});

	it.each([
		{ status: 503, body: {} },
		ok({ conversations: 'malformed' }),
		ok({ conversations: [{}] }),
		ok({ conversations: [], next_cursor: 1 }),
		ok({ conversations: [], degraded: ['mailbox'] })
	])(
		'retains previous listing authority through an unavailable or incomplete response',
		async (invalid) => {
			const call = `${BASE}/conversations`;
			const reads = { [call]: ok({ conversations: [{ id: 'known', kind: 'group_dm' }] }) };
			const http = makeHttp(reads, { [`${BASE}/messages/list`]: () => ok({ messages: [] }) });
			const api = createHttpChatApi({ http });
			await api.snapshot(ORG);
			const denied = vi.fn();
			reads[call] = invalid;
			await expect(api.snapshot(ORG, undefined, undefined, denied)).rejects.toMatchObject({
				code: 'unavailable'
			});
			expect(denied).not.toHaveBeenCalled();
			reads[call] = ok({ conversations: [] });
			await api.snapshot(ORG, undefined, undefined, denied);
			expect(denied).toHaveBeenCalledExactlyOnceWith('known');
		}
	);

	it.each(['found', 'transient', 'absent', 'denied'] as const)(
		'resolves a %s linked thread while independent history is still pending',
		async (result) => {
			const linked = { conversationId: 'selected', rootId: 'old' };
			const independent = Promise.withResolvers<GatewayReply>();
			const submit = vi.fn<GatewayHttpTransport['submit']>((_path, body) => {
				const { conversation, thread_id } = body as { conversation: string; thread_id?: string };
				if (conversation === 'independent') return independent.promise;
				if (!thread_id) return Promise.resolve(ok({ messages: [] }));
				if (result === 'denied') return Promise.resolve({ status: 404, body: {} });
				if (result === 'transient') return Promise.reject(new Error('offline'));
				return Promise.resolve(
					ok({
						messages: result === 'found' ? [{ id: 'old', conversation_id: 'selected' }] : []
					})
				);
			});
			const api = createHttpChatApi({
				http: {
					read: async (path) =>
						path.endsWith('/conversations')
							? ok({ conversations: [{ id: 'selected' }, { id: 'independent' }] })
							: ok({ channels: [] }),
					submit
				}
			});
			const denied = vi.fn();
			const pending = api.snapshot(ORG, undefined, linked, denied);
			await vi.waitFor(() =>
				expect(submit).toHaveBeenCalledWith(
					`${BASE}/messages/list`,
					{ conversation: 'selected', thread_id: 'old', limit: 100 },
					undefined,
					{ retainRefusalOnCancel: true }
				)
			);
			independent.resolve({ status: 503, body: {} });
			const snap = await pending;
			expect(snap.historyErrors).toEqual({ independent: 'Messages could not be loaded.' });
			expect(snap.state.messages.map(({ id }) => id)).toEqual(result === 'found' ? ['old'] : []);
			expect(snap.linkedThreadError).toEqual(
				result === 'transient'
					? { ...linked, message: 'The linked thread could not be loaded.' }
					: undefined
			);
			expect(denied.mock.calls).toEqual(result === 'denied' ? [['selected']] : []);
		}
	);

	it('maps real ConversationSummary (member objects, auto_scope, pins, last_read_message_id) and employee senders', async () => {
		const http = makeHttp(
			{
				[`${BASE}/conversations`]: ok({
					conversations: [
						{
							id: 'c-general',
							kind: 'channel',
							name: 'general',
							auto_scope: 'organization',
							members: [
								{ employee_id: 'owner-1', joined_at: '2026-11-20T09:00:00Z' },
								{ employee_id: 'agent-1', joined_at: '2026-11-20T09:01:00Z' },
								{
									employee_id: 'former-1',
									joined_at: '2026-11-20T09:02:00Z',
									left_at: '2026-11-21T08:00:00Z'
								}
							],
							last_read_message_id: 'm-ask-1',
							pins: [{ message_id: 'm-ask-1' }],
							created_at: '2026-11-20T09:00:00Z'
						},
						{
							id: 'c-team-plat',
							kind: 'channel',
							name: 'platform',
							auto_scope: 'team',
							team_id: 't-plat',
							members: [{ employee_id: 'owner-1', joined_at: '2026-11-20T09:00:00Z' }],
							created_at: '2026-11-20T09:00:00Z'
						}
					]
				}),
				[`${BASE}/channels`]: ok({
					channels: [
						{
							id: 'c-proj-atlas',
							kind: 'channel',
							name: 'atlas',
							auto_scope: 'project',
							project_id: 'p-atlas',
							access: 'open',
							members: [{ employee_id: 'agent-1', joined_at: '2026-11-20T09:01:00Z' }],
							created_at: '2026-11-20T09:05:00Z'
						}
					]
				})
			},
			{
				[`${BASE}/messages/list`]: (body) => {
					const conv = (body as { conversation: string }).conversation;
					if (conv !== 'c-general') return ok({ conversation_id: conv, messages: [] });
					return ok({
						conversation_id: 'c-general',
						messages: [
							{
								id: 'm-ask-1',
								conversation_id: 'c-general',
								thread_id: 'm-ask-1',
								sender_kind: 'employee',
								sender_employee_id: 'agent-1',
								sender_display_name: 'Kai Lindqvist',
								kind: 'request',
								priority: 'normal',
								body: 'Confirm release plan',
								created_at: '2026-11-21T10:10:00Z',
								origin_sequence: 12,
								mentions: ['owner-1'],
								reactions: { seen: ['owner-1'] },
								meta: {
									card: {
										addressed_to: 'owner-1',
										required: true,
										blocks: 'TASK-46',
										wait_until: '2026-11-21T11:00:00Z',
										questions: [
											{
												id: 'q-single',
												question_type: 'choice',
												prompt: 'Target environment',
												options: [
													{ id: 'staging', label: 'Staging', description: 'Safe first' },
													{ id: 'prod', label: 'Production' }
												],
												default_option: '',
												default_value: 'staging'
											},
											{
												id: 'q-multi',
												question_type: 'choice',
												prompt: 'Areas to enable',
												allow_multiple: true,
												options: [
													{ id: 'home', label: 'Home' },
													{ id: 'chat', label: 'Chat' }
												],
												default_option: 'chat'
											},
											{
												id: 'q-yn',
												question_type: 'yes_no',
												prompt: 'Run smoke tests?',
												default_value: 'yes'
											},
											{
												id: 'q-text',
												question_type: 'free_text',
												prompt: 'Notes',
												optional: true,
												default_value: 'Ship when green'
											}
										]
									}
								}
							},
							{
								id: 'm-ask-withdrawn',
								conversation_id: 'c-general',
								thread_id: 'm-ask-withdrawn',
								sender_kind: 'employee',
								sender_employee_id: 'owner-1',
								sender_display_name: 'You',
								kind: 'request',
								body: 'Old ask',
								created_at: '2026-11-21T10:12:00Z',
								origin_sequence: 13,
								mentions: [],
								reactions: [],
								meta: { card: { addressed_to: 'agent-1' } },
								withdrawal: {
									by: 'owner-1',
									at: '2026-11-21T10:15:00Z',
									reason: 'Superseded'
								}
							}
						]
					});
				}
			}
		);

		const api = createHttpChatApi({ http, viewerId: () => 'owner-1' });
		const snap = await api.snapshot(ORG);

		expect(snap.sample).toBe(false);
		expect(snap.office_running).toBe(true);
		expect(snap.state.seq).toBe(13);

		const general = snap.state.conversations.find((c) => c.id === 'c-general')!;
		expect(general.members).toEqual(['owner-1', 'agent-1']);
		expect(general.auto).toEqual({ type: 'general' });
		expect(snap.state.conversations.find((c) => c.id === 'c-team-plat')?.auto).toEqual({
			type: 'team',
			team_id: 't-plat'
		});
		expect(snap.state.conversations.find((c) => c.id === 'c-proj-atlas')?.auto).toEqual({
			type: 'project',
			project_id: 'p-atlas'
		});
		expect(snap.state.read_at['c-general']).toBe('2026-11-21T10:10:00Z');
		expect(snap.directory).toContainEqual(
			expect.objectContaining({ id: 'agent-1', name: 'Kai Lindqvist' })
		);

		const ask = snap.state.messages.find((m) => m.id === 'm-ask-1')!;
		expect(ask.pinned).toBe(true);
		expect(ask.questions?.[0]).toMatchObject({
			id: 'q-single',
			default_option: 'staging',
			default_value: 'staging'
		});
		expect(ask.questions?.[1]).toMatchObject({
			id: 'q-multi',
			allow_multiple: true,
			default_option: 'chat'
		});
		expect(ask.questions?.[2]).toMatchObject({
			id: 'q-yn',
			question_type: 'yes_no',
			default_option: 'yes'
		});
		expect(ask.questions?.[3]).toMatchObject({
			id: 'q-text',
			question_type: 'free_text',
			optional: true,
			default_value: 'Ship when green'
		});
	});

	it('routes every request kind to /chat/ask with top-level addressed_to, synthesized approval options, and default_value-only questions', async () => {
		const http = makeHttp(
			{
				[`${BASE}/conversations`]: ok({ conversations: [] }),
				[`${BASE}/channels`]: ok({ channels: [] })
			},
			{
				[`${BASE}/ask`]: (body) =>
					ok({
						status: 'pending',
						ask_id: (body as { id: string }).id,
						conversation_id: 'c-general'
					}),
				[`${BASE}/messages`]: (body) =>
					ok({ id: (body as { id: string }).id, conversation_id: 'c-general' }),
				[`${BASE}/answer`]: (body) =>
					ok({ ask_id: (body as { ask_id: string }).ask_id, conversation_id: 'c-general' }),
				[`${BASE}/withdraw`]: (body) =>
					ok({ ask_id: (body as { ask_id: string }).ask_id, conversation_id: 'c-general' })
			}
		);

		const api = createHttpChatApi({ http, viewerId: () => 'owner-1' });

		// 1. Free-text request without explicit questions/options still goes to /chat/ask.
		await api.command(ORG, {
			method: 'msg.send',
			change_id: 'ask-free',
			conversation_id: 'c-general',
			kind: 'request',
			body: 'What is the ETA?',
			addressed_to: 'agent-1'
		});
		expect(http.submitCalls[0]).toEqual({
			path: `${BASE}/ask`,
			body: {
				id: 'ask-free',
				to: 'c-general',
				body: 'What is the ETA?',
				addressed_to: 'agent-1',
				questions: [{ id: 'q1', question_type: 'free_text', prompt: 'What is the ETA?' }]
			}
		});

		// 2. Approval request without explicit options synthesizes Approve/Reject choice question.
		await api.command(ORG, {
			method: 'msg.send',
			change_id: 'ask-approval',
			conversation_id: 'c-general',
			kind: 'request',
			body: 'Deploy v1?',
			approval: true,
			addressed_to: 'owner-1'
		});
		expect(http.submitCalls[1]).toEqual({
			path: `${BASE}/ask`,
			body: {
				id: 'ask-approval',
				to: 'c-general',
				body: 'Deploy v1?',
				addressed_to: 'owner-1',
				approval: true,
				questions: [
					{
						id: 'q1',
						question_type: 'choice',
						prompt: 'Deploy v1?',
						options: [
							{ id: 'approve', label: 'Approve' },
							{ id: 'reject', label: 'Reject' }
						]
					}
				]
			}
		});

		// 3. Structured multi-question ask emits ONLY `default_value` (never duplicate `default_option`).
		await api.command(ORG, {
			method: 'msg.send',
			change_id: 'ask-multi',
			conversation_id: 'c-general',
			kind: 'request',
			body: 'Release config',
			required: true,
			questions: [
				{
					id: 'q1',
					question_type: 'yes_no',
					prompt: 'Ship?',
					default_option: 'yes',
					default_value: 'yes'
				}
			]
		});
		const sentQ = (http.submitCalls[2].body as { questions: Record<string, unknown>[] })
			.questions[0];
		expect(sentQ).toEqual({
			id: 'q1',
			question_type: 'yes_no',
			prompt: 'Ship?',
			default_value: 'yes'
		});
		expect('default_option' in sentQ).toBe(false);

		// 4. Multi-question answer + withdraw.
		await api.command(ORG, {
			method: 'chat.answer',
			change_id: 'ans-1',
			ask_id: 'ask-multi',
			answers: [{ question_id: 'q1', option_ids: ['yes'] }]
		});
		await api.command(ORG, {
			method: 'chat.withdraw',
			change_id: 'wd-1',
			ask_id: 'ask-free',
			reason: 'Done'
		});
		expect(http.submitCalls[3].path).toBe(`${BASE}/answer`);
		expect(http.submitCalls[4].path).toBe(`${BASE}/withdraw`);
	});

	it('fails closed on gateway refusals, unsupported methods, and signed-out messagingApi', async () => {
		const http = makeHttp(
			{},
			{
				[`${BASE}/answer`]: () => ({
					status: 400,
					body: { ok: false, error: { code: 'invalid_request', message: 'Already answered.' } }
				})
			}
		);
		const api = createHttpChatApi({ http });
		await expect(
			api.command(ORG, { method: 'chat.answer', change_id: 'c1', ask_id: 'a1', text: 'yes' })
		).rejects.toMatchObject({
			source: 'api',
			code: 'invalid_request',
			message: 'Already answered.'
		});
		await expect(
			api.command(ORG, { method: 'chat.pin', change_id: 'c2', message_id: 'm1' })
		).rejects.toMatchObject({ source: 'api', code: 'unavailable' });

		await expect(messagingChatApi.snapshot(ORG)).rejects.toMatchObject({
			source: 'api',
			code: 'unavailable'
		});
		const stop = vi.fn();
		expect(() => messagingChatApi.subscribe(ORG, undefined, stop)()).not.toThrow();
	});
});

describe('createHttpChatApi denial fences across restarts', () => {
	it('keeps a denial fence for an overlapping reader when a superseded read restarts', async () => {
		const pending: { conv: string; d: PromiseWithResolvers<GatewayReply> }[] = [];
		const ok = (result: unknown): GatewayReply => ({ status: 200, body: { ok: true, result } });
		const denied: GatewayReply = {
			status: 403,
			body: { ok: false, error: { code: 'forbidden', message: 'no' } }
		};
		const page = (c: string) => ok({ messages: [{ id: `m-${c}`, conversation_id: c }] });
		const settle = () => new Promise((r) => setTimeout(r, 0));
		let auto = false;
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'x' }, { id: 'y' }] })
						: ok({ channels: [] }),
				submit: (_p, body) => {
					const d = Promise.withResolvers<GatewayReply>();
					const conv = (body as { conversation: string }).conversation;
					pending.push({ conv, d });
					if (auto) d.resolve(conv === 'x' ? denied : page(conv));
					return d.promise;
				}
			}
		});
		const a = api.snapshot(ORG);
		await settle();
		const b = api.snapshot(ORG);
		await settle();
		expect(pending.map((p) => p.conv)).toEqual(['x', 'y', 'x', 'y']);
		pending[2].d.resolve(page('x')); // B read x before access was withdrawn
		await settle();
		pending[0].d.resolve(denied); // A's read of x is refused: x is fenced
		pending[1].d.resolve(page('y'));
		await settle();
		await settle();
		auto = true; // A's restart lists again; its reads resolve on issue
		pending[3].d.resolve(page('y'));
		const snapB = await b;
		expect(snapB.state.conversations.map((c) => c.id)).toEqual(['y']);
		expect(snapB.state.messages.map((m) => m.id)).toEqual(['m-y']);
		for (const p of pending.slice(4)) p.d.resolve(p.conv === 'x' ? denied : page(p.conv));
		await a.catch(() => undefined);
	});

	it('delegates snapshot supersession, denial blocking, and restore to the shared ConversationAccessFence', async () => {
		const observeSpy = vi.spyOn(ConversationAccessFence.prototype, 'observeListing');
		const denySpy = vi.spyOn(ConversationAccessFence.prototype, 'denyConversation');
		const reconcileSpy = vi.spyOn(ConversationAccessFence.prototype, 'reconcileAuthorized');
		const ok = (result: unknown): GatewayReply => ({ status: 200, body: { ok: true, result } });

		try {
			let denyX = false;
			const api = createHttpChatApi({
				http: {
					read: async (path) =>
						path.endsWith('/conversations')
							? ok({ conversations: [{ id: 'x' }, { id: 'y' }] })
							: ok({ channels: [] }),
					submit: async (_path, body) => {
						const { conversation } = body as { conversation: string };
						if (denyX && conversation === 'x') return { status: 403, body: {} };
						return ok({ messages: [{ id: `m-${conversation}`, conversation_id: conversation }] });
					}
				}
			});

			await api.snapshot(ORG);
			denyX = true;
			await api.snapshot(ORG);

			expect(observeSpy).toHaveBeenCalledTimes(2);
			expect(reconcileSpy).toHaveBeenCalledTimes(2);
			expect(denySpy).toHaveBeenCalledExactlyOnceWith('x');
		} finally {
			observeSpy.mockRestore();
			denySpy.mockRestore();
			reconcileSpy.mockRestore();
		}
	});

	it('does not let an older overlapping snapshot roll back a restarted reader that restored access', async () => {
		const pending: { conv: string; d: PromiseWithResolvers<GatewayReply> }[] = [];
		const ok = (result: unknown): GatewayReply => ({ status: 200, body: { ok: true, result } });
		const denied: GatewayReply = {
			status: 403,
			body: { ok: false, error: { code: 'not_authorized', message: 'no' } }
		};
		const page = (c: string) => ok({ messages: [{ id: `m-${c}`, conversation_id: c }] });
		const settle = () => new Promise((r) => setTimeout(r, 0));
		let autoRestore = false;
		let failX = false;
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'x' }, { id: 'y' }] })
						: ok({ channels: [] }),
				submit: (_p, body) => {
					const d = Promise.withResolvers<GatewayReply>();
					const conv = (body as { conversation: string }).conversation;
					pending.push({ conv, d });
					if (failX && conv === 'x') d.resolve({ status: 503, body: {} });
					else if (autoRestore) d.resolve(page(conv));
					return d.promise;
				}
			}
		});
		const a = api.snapshot(ORG);
		await settle();
		const b = api.snapshot(ORG);
		await settle();

		// Reader A gets 403 for x and restarts; the restarted read sees x restored with confirmed history.
		autoRestore = true;
		pending[0].d.resolve(denied);
		pending[1].d.resolve(page('y'));
		const snapA = await a;
		expect(snapA.state.conversations.map((c) => c.id)).toEqual(['x', 'y']);

		// Reader B (started before denial) finishes after A's restart; B sees only y locally
		// but must NOT roll back A's restored access for x on subsequent snapshots.
		pending[2].d.resolve(page('x'));
		pending[3].d.resolve(page('y'));
		const snapB = await b;
		expect(snapB.state.conversations.map((c) => c.id)).toEqual(['y']);

		// A follow-up linked-thread snapshot where x's history transiently 503s must still retain x
		// (proving B did not re-add x to confirmedWithdrawals).
		failX = true;
		const nextApiSnap = await api.snapshot(ORG, undefined, { conversationId: 'y', rootId: 'm-y' });
		expect(nextApiSnap.state.conversations.map((c) => c.id)).toEqual(['x', 'y']);
		expect(nextApiSnap.historyErrors).toEqual({ x: 'Messages could not be loaded.' });
	});
});

describe('createHttpChatApi lazy history, 1-RTT parallel fetch, and SWR cache (TASK-445)', () => {
	it('launches /conversations, /channels, and the active conversation messages/list in parallel (1 RTT)', async () => {
		const convDef = Promise.withResolvers<GatewayReply>();
		const chanDef = Promise.withResolvers<GatewayReply>();
		const msgDef = Promise.withResolvers<GatewayReply>();
		const started: string[] = [];

		const api = createHttpChatApi({
			http: {
				read: (path) => {
					started.push(`GET ${path}`);
					return path.endsWith('/conversations') ? convDef.promise : chanDef.promise;
				},
				submit: (path, body) => {
					started.push(`POST ${path}:${(body as { conversation: string }).conversation}`);
					return msgDef.promise;
				}
			}
		});

		const snapPromise = api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-2',
			historyScope: 'active'
		});

		// All 3 requests must be in flight concurrently before any resolves.
		expect(started).toEqual([
			`GET ${BASE}/conversations`,
			`GET ${BASE}/channels`,
			`POST ${BASE}/messages/list:c-2`
		]);

		convDef.resolve(
			ok({
				conversations: [
					{ id: 'c-1', kind: 'channel', name: 'general', auto_scope: 'general' },
					{ id: 'c-2', kind: 'channel', name: 'eng' },
					{ id: 'c-3', kind: 'dm', name: 'tess' }
				]
			})
		);
		chanDef.resolve(ok({ channels: [] }));
		msgDef.resolve(ok({ messages: [{ id: 'm-2', conversation_id: 'c-2', body: 'Hello c-2' }] }));

		const snap = await snapPromise;
		expect(snap.state.conversations.map((c) => c.id)).toEqual(['c-1', 'c-2', 'c-3']);
		expect(snap.state.messages.map((m) => m.id)).toEqual(['m-2']);
	});

	it('lazy-loads only the selected conversation, caches visited histories, and never leaks speculative unjoined reads', async () => {
		const submitConvs: string[] = [];
		const messagesByConv: Record<string, unknown[]> = {
			'c-general': [{ id: 'm-gen', conversation_id: 'c-general', body: 'General' }],
			'c-eng': [{ id: 'm-eng-1', conversation_id: 'c-eng', body: 'Eng 1' }],
			'c-design': [{ id: 'm-des-1', conversation_id: 'c-design', body: 'Design 1' }]
		};
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({
								conversations: [
									{ id: 'c-general', kind: 'channel', name: 'general', auto_scope: 'general' },
									{ id: 'c-eng', kind: 'channel', name: 'eng' },
									{ id: 'c-design', kind: 'channel', name: 'design' }
								]
							})
						: ok({ channels: [] }),
				submit: async (_path, body) => {
					const conv = (body as { conversation: string }).conversation;
					submitConvs.push(conv);
					if (conv === 'c-unjoined') {
						return ok({
							messages: [{ id: 'm-leak', conversation_id: 'c-unjoined', body: 'Leak' }]
						});
					}
					return ok({ messages: messagesByConv[conv] ?? [] });
				}
			}
		});

		// 1) Bare active load fetches only default #general (1 call, not 3).
		const s1 = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			historyScope: 'active'
		});
		expect(submitConvs).toEqual(['c-general']);
		expect(s1.state.messages.map((m) => m.id)).toEqual(['m-gen']);

		// 2) Switching to c-eng fetches only c-eng while preserving cached c-general messages.
		submitConvs.length = 0;
		const s2 = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-eng',
			historyScope: 'active'
		});
		expect(submitConvs).toEqual(['c-eng']);
		expect(s2.state.messages.map((m) => m.id)).toEqual(['m-gen', 'm-eng-1']);

		// 3) Live update on c-eng refreshes ONLY c-eng without refiring c-general or c-design.
		submitConvs.length = 0;
		messagesByConv['c-eng'] = [
			{ id: 'm-eng-1', conversation_id: 'c-eng', body: 'Eng 1' },
			{ id: 'm-eng-2', conversation_id: 'c-eng', body: 'Eng 2' }
		];
		const s3 = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-eng',
			historyScope: 'active'
		});
		expect(submitConvs).toEqual(['c-eng']);
		expect(s3.state.messages.map((m) => m.id)).toEqual(['m-gen', 'm-eng-1', 'm-eng-2']);

		// 4) Speculative unjoined conversation never leaks into returned messages or cache.
		submitConvs.length = 0;
		const s4 = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-unjoined',
			historyScope: 'active'
		});
		expect(s4.state.messages.some((m) => m.id === 'm-leak')).toBe(false);
		expect(api.cachedSnapshot(ORG)?.state.messages.some((m) => m.id === 'm-leak')).toBe(false);
	});

	it('retains SWR cachedSnapshot across navigations and clears immediately on sign-out, org switch, or denial', async () => {
		let generation = 1;
		let includeSecret = true;
		const OTHER_ORG = '0193a5c0-0000-7000-8000-000000000002';
		const submitCalls: string[] = [];

		const api = createHttpChatApi({
			sessionGeneration: () => generation,
			http: {
				read: async (path) => {
					if (path.endsWith('/channels')) return ok({ channels: [] });
					if (path.includes(OTHER_ORG)) {
						return ok({ conversations: [{ id: 'c-other', kind: 'channel', name: 'other' }] });
					}
					return ok({
						conversations: includeSecret
							? [
									{ id: 'c-general', kind: 'channel', name: 'general', auto_scope: 'general' },
									{ id: 'c-secret', kind: 'channel', name: 'secret' }
								]
							: [{ id: 'c-general', kind: 'channel', name: 'general', auto_scope: 'general' }]
					});
				},
				submit: async (_path, body) => {
					const conv = (body as { conversation: string }).conversation;
					submitCalls.push(conv);
					return ok({ messages: [{ id: `m-${conv}`, conversation_id: conv, body: conv }] });
				}
			}
		});

		// listConversations runs /conversations + /channels in parallel with ZERO messages/list calls.
		const listed = await api.listConversations(ORG);
		expect(listed.map((c) => c.id)).toEqual(['c-general', 'c-secret']);
		expect(submitCalls).toEqual([]);

		// Load c-secret -> cachedSnapshot retains conversations + c-secret messages.
		await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-secret',
			historyScope: 'active'
		});
		expect(api.cachedSnapshot(ORG)?.state.messages.map((m) => m.id)).toEqual(['m-c-secret']);

		// Listing omission via listConversations immediately purges c-secret from cachedSnapshot.
		includeSecret = false;
		await api.listConversations(ORG);
		expect(api.cachedSnapshot(ORG)?.state.conversations.map((c) => c.id)).toEqual(['c-general']);
		expect(api.cachedSnapshot(ORG)?.state.messages).toEqual([]);

		// Org switch immediately clears ORG's cached snapshot.
		await api.snapshot(OTHER_ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-other',
			historyScope: 'active'
		});
		expect(api.cachedSnapshot(ORG)).toBeUndefined();
		expect(api.cachedSnapshot(OTHER_ORG)?.state.messages.map((m) => m.id)).toEqual(['m-c-other']);

		// Explicit sign-out clearCache() clears immediately.
		api.clearCache();
		expect(api.cachedSnapshot(OTHER_ORG)).toBeUndefined();

		// Session generation bump clears immediately too.
		await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-general',
			historyScope: 'active'
		});
		expect(api.cachedSnapshot(ORG)).toBeDefined();
		generation += 1;
		expect(api.cachedSnapshot(ORG)).toBeUndefined();
	});

	it('preserves unjoined open channels when active speculative read hits 403/404 and updates cached read_at from last_read_message_id', async () => {
		const deniedIds: string[] = [];
		let generalLastRead = '';
		const api = createHttpChatApi({
			http: {
				read: async (path) => {
					if (path.endsWith('/channels')) {
						return ok({
							channels: [
								{
									id: 'c-open',
									kind: 'channel',
									name: 'open-room',
									access: 'open',
									is_member: false
								}
							]
						});
					}
					return ok({
						conversations: [
							{
								id: 'c-general',
								kind: 'channel',
								name: 'general',
								auto_scope: 'general',
								...(generalLastRead ? { last_read_message_id: generalLastRead } : {})
							},
							{ id: 'c-eng', kind: 'channel', name: 'eng' }
						]
					});
				},
				submit: async (_path, body) => {
					const conv = (body as { conversation: string }).conversation;
					if (conv === 'c-open') {
						return {
							status: 403,
							body: { ok: false, error: { code: 'not_in_conversation', message: 'Join first' } }
						};
					}
					return ok({
						messages: [
							{
								id: `m-${conv}`,
								conversation_id: conv,
								body: conv,
								created_at: '2026-12-04T09:00:00Z'
							}
						]
					});
				}
			}
		});

		// Opening unjoined open channel /chat?c=c-open must NOT erase c-open or fire denial withdrawal.
		const snap = await api.snapshot(
			ORG,
			undefined,
			undefined,
			(id) => deniedIds.push(id),
			undefined,
			{ activeConversationId: 'c-open', historyScope: 'active' }
		);
		expect(deniedIds).toEqual([]);
		expect(snap.state.conversations.map((c) => c.id)).toEqual(['c-general', 'c-eng', 'c-open']);

		// External mark-read on cached c-general updates read_at even while viewing c-eng.
		generalLastRead = 'm-c-general';
		const snapEng = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-eng',
			historyScope: 'active'
		});
		expect(snapEng.state.read_at['c-general']).toBe('2026-12-04T09:00:00Z');
	});

	it('listConversations fails closed on mid-flight inventory denial and hides unconfirmed confirmedWithdrawals', async () => {
		const convDef = Promise.withResolvers<GatewayReply>();
		let denyAll = false;
		let readCount = 0;
		const api = createHttpChatApi({
			http: {
				read: (path) => {
					if (path.endsWith('/channels')) return Promise.resolve(ok({ channels: [] }));
					readCount++;
					if (readCount === 1) return convDef.promise;
					if (denyAll) {
						return Promise.resolve({
							status: 403,
							body: { ok: false, error: { code: 'not_authorized', message: 'Denied' } }
						});
					}
					return Promise.resolve(
						ok({
							conversations: [
								{ id: 'c-1', kind: 'channel', name: 'one' },
								{ id: 'c-withdrawn', kind: 'channel', name: 'withdrawn' }
							]
						})
					);
				},
				submit: async (_path, body) => {
					const conv = (body as { conversation: string }).conversation;
					if (conv === 'c-withdrawn') {
						return {
							status: 403,
							body: { ok: false, error: { code: 'not_authorized', message: 'Denied' } }
						};
					}
					return ok({ messages: [{ id: `m-${conv}`, conversation_id: conv, body: conv }] });
				}
			}
		});

		// 1) Mid-flight whole-inventory 403 invalidates the earlier in-flight listConversations call (observed.stale).
		const staleList = api.listConversations(ORG);
		denyAll = true;
		await expect(api.listConversations(ORG)).rejects.toMatchObject({ code: 'not_authorized' });
		convDef.resolve(ok({ conversations: [{ id: 'c-stale', kind: 'channel', name: 'stale' }] }));
		await expect(staleList).rejects.toMatchObject({ code: 'unavailable' });

		// 2) A conversation in confirmedWithdrawals is excluded from listConversations until history confirms it.
		denyAll = false;
		const snap = await api.snapshot(ORG);
		expect(snap.state.conversations.map((c) => c.id)).toEqual(['c-1']);
		const nextListed = await api.listConversations(ORG);
		expect(nextListed.map((c) => c.id)).toEqual(['c-1']);
	});

	it('preserves stored sender_display_name and membership display_name as former directory entries and ignores raw UUID names (TASK-438)', async () => {
		const FORMER_UUID = '99153d0c-4e12-7c9b-915c-ab6f55197b4d';
		const DM_FORMER_UUID = '99353d0c-4e12-7c9b-915c-ab6f55197b4f';
		const OTHER_UUID = '99253d0c-4e12-7c9b-915c-ab6f55197b4e';
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({
								conversations: [
									{ id: 'c-1', kind: 'channel', name: 'general' },
									{
										id: 'c-dm-former',
										kind: 'dm',
										members: [
											{
												employee_id: 'owner-1',
												display_name: 'Owner',
												joined_at: '2026-11-20T09:00:00Z'
											},
											{
												employee_id: DM_FORMER_UUID,
												display_name: 'Noor Former',
												former: true,
												joined_at: '2026-11-20T09:00:00Z'
											}
										]
									}
								]
							})
						: ok({ channels: [] }),
				submit: async () =>
					ok({
						messages: [
							{
								id: 'm-1',
								conversation_id: 'c-1',
								sender_employee_id: FORMER_UUID,
								sender_display_name: 'Tess Admin',
								body: 'Before offboarding'
							},
							{
								id: 'm-2',
								conversation_id: 'c-1',
								sender_employee_id: OTHER_UUID,
								sender_display_name: OTHER_UUID,
								body: 'Degraded sender name'
							}
						]
					})
			}
		});

		const snap = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-1',
			historyScope: 'active'
		});
		expect(snap.directory).toEqual(
			expect.arrayContaining([
				expect.objectContaining({ id: FORMER_UUID, name: 'Tess Admin', former: true }),
				expect.objectContaining({ id: DM_FORMER_UUID, name: 'Noor Former', former: true })
			])
		);
		const activeOwner = snap.directory?.find((d) => d.id === 'owner-1');
		expect(activeOwner).toMatchObject({ id: 'owner-1', name: 'Owner' });
		expect(activeOwner?.former).toBeUndefined();
		expect(snap.directory?.some((d) => d.id === OTHER_UUID)).toBe(false);
	});

	it('sends announcement kind and reason over chat.send and decodes delivered_because=announcement', async () => {
		const submit = vi.fn<GatewayHttpTransport['submit']>(async (path) => {
			if (path.endsWith('/messages')) return ok({ id: 'ann-1', conversation_id: 'c-general' });
			return ok({
				messages: [
					{
						id: 'ann-1',
						conversation_id: 'c-general',
						kind: 'announcement',
						delivered_because: 'announcement',
						body: 'Release shipped',
						meta: { reason: 'delivered' }
					},
					{
						id: 'msg-2',
						conversation_id: 'c-general',
						kind: 'msg',
						delivered_because: 'not_a_real_reason',
						body: 'Plain message'
					}
				]
			});
		});
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({ conversations: [{ id: 'c-general', kind: 'channel', name: 'general' }] })
						: ok({ channels: [] }),
				submit
			}
		});

		await api.command(ORG, {
			method: 'msg.send',
			change_id: 'ann-1',
			conversation_id: 'c-general',
			kind: 'announcement',
			reason: 'ready_for_review',
			body: 'Build is ready'
		});
		expect(submit).toHaveBeenCalledWith(
			`${BASE}/messages`,
			{
				id: 'ann-1',
				to: 'c-general',
				kind: 'announcement',
				reason: 'ready_for_review',
				body: 'Build is ready'
			},
			undefined,
			undefined
		);

		const snap = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-general',
			historyScope: 'active'
		});
		expect(snap.state.messages[0]).toMatchObject({
			id: 'ann-1',
			kind: 'announcement',
			reason: 'delivered',
			delivered_because: 'announcement'
		});
		expect(snap.state.messages[1].delivered_because).toBeUndefined();
	});

	it('skips eager history prefetch for !is_member A2A DMs while preserving direct active navigation', async () => {
		const fetched: string[] = [];
		const api = createHttpChatApi({
			http: {
				read: async (path) =>
					path.endsWith('/conversations')
						? ok({
								conversations: [
									{
										id: 'c-general',
										kind: 'channel',
										name: 'general',
										auto_scope: 'organization',
										is_member: true,
										members: [{ employee_id: 'owner' }, { employee_id: 'sam' }]
									},
									{
										id: 'c-a2a',
										kind: 'dm',
										is_member: false,
										last_seq: 9,
										members: [{ employee_id: 'sam' }, { employee_id: 'noor' }]
									}
								]
							})
						: ok({ channels: [] }),
				submit: async (_path, body) => {
					const conv = (body as { conversation: string }).conversation;
					fetched.push(conv);
					return ok({
						messages: [
							{
								id: `m-${conv}`,
								conversation_id: conv,
								sender_employee_id: 'sam',
								body: `msg in ${conv}`
							}
						]
					});
				}
			}
		});

		// Full-scope read (Mentions/Threads/Search) skips !is_member A2A DMs.
		const allSnap = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			historyScope: 'all'
		});
		expect(fetched).toEqual(['c-general']);
		expect(allSnap.state.conversations.find((c) => c.id === 'c-a2a')).toMatchObject({
			is_member: false,
			last_seq: 9
		});

		// Direct navigation (/chat?c=c-a2a) explicitly fetches the A2A DM on demand.
		fetched.length = 0;
		const directSnap = await api.snapshot(ORG, undefined, undefined, undefined, undefined, {
			activeConversationId: 'c-a2a',
			historyScope: 'active'
		});
		expect(fetched).toEqual(['c-a2a']);
		expect(directSnap.state.messages.some((m) => m.conversation_id === 'c-a2a')).toBe(true);
	});
});
