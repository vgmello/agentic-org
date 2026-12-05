import { describe, expect, it, vi } from 'vitest';
import type { OrgSnapshot } from '$lib/proto';
import type { InboxItem } from '$lib/modules/inbox/types';
import type { TaskRow } from '$lib/modules/workitems/types';
import { createHttpInboxApi } from '$lib/modules/inbox/http-api';
import { createSessionJsonRequests } from '$lib/platform/auth/session-http-helpers';
import { createJsonHttp } from '$lib/platform/http/json-http';
import { deriveStreamEntries } from './features/command-center/assembly-stream';
import { createHttpActivityApi } from './http-api';

const SNAPSHOT: OrgSnapshot = {
	position: { epoch: 1, seq: 5 },
	teams: [{ id: 'team-1', name: 'Core', slug: 'core', version: 1 }],
	members: [
		{ id: 'm-1', name: 'Alex Kim', kind: 'person', owner: true, version: 1 },
		{ id: 'm-2', name: 'Worker EU', kind: 'agent', version: 1 }
	],
	projects: [{ id: 'proj-1', name: 'Agentic Org v1', key: 'P-1', archived: false, version: 1 }],
	areas: []
};

const member = (employee_id: string) => ({ employee_id, joined_at: '2026-11-25T09:00:00Z' });

const TASK_ROW: TaskRow = {
	id: 'task-1',
	ref: 'T-A1',
	revision: 2,
	type: 'task',
	title: 'Verify EU worker',
	status: 'in_progress',
	priority: 'high',
	severity: null,
	effort: null,
	project: { id: 'proj-1', name: 'Agentic Org v1', number: 1 },
	team: { id: 'team-1', name: 'Core' },
	assignedTeam: { id: 'team-1', name: 'Core' },
	assignee: { id: 'm-2', name: 'Worker EU', kind: 'agent' },
	reporter: { id: 'm-1', name: 'Alex Kim', kind: 'person' },
	createdAt: '2026-11-25T10:00:00Z',
	updatedAt: '2026-11-25T12:00:00Z',
	statusAt: '2026-11-25T11:00:00Z',
	checklist: { done: 1, total: 2, requiredLeft: 0 },
	blockedReason: null,
	reopenCount: 0,
	needsMe: null,
	budget: null,
	awaitingVerification: false
};

const INBOX_ITEM: InboxItem = {
	id: 'in-1',
	kind: 'decision',
	source: 'Release',
	title: 'Approve v1 release cut',
	who: { id: 'm-2', name: 'm-2', kind: 'agent' },
	why: 'All checks passed',
	project: { id: 'proj-1', name: 'Agentic Org v1' },
	created_at: '2026-11-25T13:00:00Z',
	actions: ['approve', 'deny'],
	state: 'open'
};

describe('createHttpActivityApi', () => {
	it('synthesizes sorted work, chat, and decision rows and hydrates actor names', async () => {
		const requests: unknown[] = [];
		const attachment = {
			id: 'attachment-1',
			filename: 'report.pdf',
			mime_type: 'application/pdf',
			byte_count: 103,
			artifact_status: 'final',
			created_at: '2026-11-25T14:00:00Z',
			uploaded_by_employee_id: 'm-2'
		};
		const api = createHttpActivityApi({
			http: {
				read: async (path) => {
					if (path.endsWith('/chat/conversations')) {
						return {
							status: 200,
							body: {
								ok: true,
								result: {
									conversations: [
										{
											id: 'c-1',
											kind: 'channel',
											name: 'general',
											members: [member('m-1'), member('m-2')],
											is_member: true,
											auto_scope: 'project',
											project_id: 'proj-1'
										},
										{
											id: 'c-2',
											kind: 'dm',
											members: [member('m-2'), member('m-3')],
											is_member: false
										}
									]
								}
							}
						};
					}
					return { status: 404, body: { ok: false } };
				},
				submit: async (path, body) => {
					if (path.endsWith('/chat/messages/list')) {
						requests.push(body);
						if ((body as { conversation: string }).conversation === 'c-2') {
							return {
								status: 200,
								body: {
									result: {
										messages: [
											{
												id: 'agent-dm',
												conversation_id: 'c-2',
												thread_id: 'agent-dm',
												sender_employee_id: 'm-2',
												body: 'Handoff complete.',
												created_at: '2026-11-25T10:30:00Z'
											}
										]
									}
								}
							};
						}
						return {
							status: 200,
							body: {
								ok: true,
								result: {
									messages: [
										{
											id: 'msg-1',
											thread_id: 'msg-1',
											conversation_id: 'c-1',
											sender_employee_id: 'm-2',
											kind: 'announcement',
											body: 'Build passed on Linux x86_64.',
											attachments: [attachment],
											created_at: '2026-11-25T14:00:00Z'
										},
										{
											id: 'reply-1',
											conversation_id: 'c-1',
											thread_id: 'msg-1',
											sender_employee_id: 'm-1',
											body: 'Acknowledged.',
											created_at: '2026-11-25T14:05:00Z'
										},
										{
											id: 'msg-2',
											conversation_id: 'c-1',
											thread_id: 'msg-2',
											sender_employee_id: 'm-2',
											body: 'Separate topic.',
											created_at: '2026-11-25T11:00:00Z'
										}
									]
								}
							}
						};
					}
					return { status: 404, body: { ok: false } };
				}
			},
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: {
				queue: async () =>
					({
						rows: [TASK_ROW],
						viewer: { employee: null, teamIds: [], owner: true, admin: true },
						needsMeSources: []
					}) as never
			},
			inboxApi: {
				list: async (_id, _signal, _open, onSnoozedChat) => {
					onSnoozedChat?.({ messageIds: ['ask-1', 'outside-query'], complete: false });
					return [{ ...INBOX_ITEM, state: 'snoozed', snoozedChatMessageId: 'ask-1' }];
				}
			},
			viewerId: () => 'm-1'
		});

		const allPage = await api.feed('org-1', { kind: 'all' }, 50);
		expect(allPage.sources.messaging).toBe('connected');
		expect(allPage.rows.map((r) => r.id)).toEqual([
			'chat:msg-1',
			'work:task-1:2',
			'chat:msg-2',
			'chat:agent-dm'
		]);
		expect(allPage.rows[0].thread).toMatchObject({ conversationId: 'c-1', id: 'msg-1' });
		expect(allPage.rows[0].attachments?.[0]).toMatchObject(attachment);
		expect(allPage.rows[1].href).toEqual({ path: '/work/T-A1', label: 'T-A1' });

		const decPage = await api.feed('org-1', { kind: 'decision' }, 50);
		expect(decPage.snoozedChat).toEqual({
			messageIds: ['ask-1', 'outside-query'],
			complete: false
		});
		expect(decPage.rows).toMatchObject([
			{ id: 'inbox:in-1', actor: { name: 'Worker EU' }, snoozedChatMessageId: 'ask-1' }
		]);

		const opts = await api.options('org-1');
		expect(opts.projects).toEqual([{ id: 'proj-1', name: 'Agentic Org v1' }]);
		expect(opts.teams).toEqual([{ id: 'team-1', name: 'Core' }]);

		requests.length = 0;
		const thread = await api.thread('org-1', { conversationId: 'c-1', id: 'msg-1' });
		expect(requests).toEqual([{ conversation: 'c-1', limit: 30, thread_id: 'msg-1' }]);
		expect(thread.messages[0].attachments?.[0]).toMatchObject(attachment);
		expect(thread.counterpart.name).toBe('Worker EU');
		expect(thread.ownerMayReply).toBe(true);
		expect(thread.messages.map((message) => message.id)).toEqual(['msg-1', 'reply-1']);

		const inspected = await api.thread('org-1', { conversationId: 'c-2', id: 'agent-dm' });
		expect(inspected.ownerMayReply).toBe(false);
		expect(inspected.messages.map((message) => message.id)).toEqual(['agent-dm']);
	});

	it('scopes chat reads before capping them and keeps the same scope on live updates', async () => {
		let currentMessage = 'current';
		let triggerSse: (() => void) | undefined;
		const olderConversations = Array.from({ length: 20 }, (_, index) => ({
			id: String(index),
			project_id: 'proj-1',
			team_id: 'team-1',
			last_message_id: String(index),
			last_message_at: '2026-11-25T10:00:00Z'
		}));
		const newest = {
			id: 'latest',
			project_id: 'proj-1',
			team_id: 'team-1',
			last_message_id: 'initial',
			last_message_at: '2026-11-25T12:00:00Z',
			is_member: false
		};
		const conversations = [
			{ ...newest, id: 'other-project', project_id: 'proj-2' },
			{ ...newest, id: 'other-team', team_id: 'team-2' },
			...olderConversations,
			newest
		];
		const submit = vi.fn(async (_path: string, body: unknown) => {
			const { conversation } = body as { conversation: string };
			return {
				status: 200,
				body: {
					ok: true,
					result: {
						messages:
							conversation === 'latest'
								? [
										{
											id: currentMessage,
											conversation_id: conversation,
											sender_employee_id: 'm-2',
											created_at: newest.last_message_at
										}
									]
								: []
					}
				}
			};
		});
		const api = createHttpActivityApi({
			http: {
				read: async () => ({ status: 200, body: { ok: true, result: { conversations } } }),
				submit
			},
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: { queue: async () => ({ rows: [] }) as never },
			inboxApi: { list: async () => [] },
			subscribe: (_orgId, _positions, callback) => {
				triggerSse = callback;
				return () => {};
			}
		});
		const scope = { project: 'proj-1', team: 'team-1' };
		const initial = await api.feed('org-1', { kind: 'all', ...scope }, 50);
		const expectedReads = ['latest', ...olderConversations.slice(0, 19).map(({ id }) => id)];
		const idsRead = () =>
			submit.mock.calls.map(([, body]) => (body as { conversation: string }).conversation);
		expect(idsRead()).toEqual(expectedReads);
		expect(initial.rows.map(({ id }) => id)).toEqual(['chat:current']);

		submit.mockClear();
		const emptyScope = await api.feed('org-1', { kind: 'all', project: 'missing' }, 50);
		expect(emptyScope.rows).toEqual([]);
		expect(emptyScope.organizationEmpty).toBe(false);
		expect(submit).not.toHaveBeenCalled();

		const onChange = vi.fn();
		const stop = await api.subscribe('org-1', undefined, onChange);
		submit.mockClear();
		currentMessage = 'live';
		triggerSse?.();
		expect(onChange).toHaveBeenCalledOnce();
		const updated = await api.feed('org-1', { kind: 'all', ...scope }, 50);
		expect(updated.rows.map(({ id }) => id)).toEqual(['chat:live']);
		expect(updated.authorizedConversationIds).toEqual(conversations.map(({ id }) => id));
		expect(idsRead()).toEqual(expectedReads);
		stop();
	});

	it('keeps attachments on top-level posts with independent row IDs and canonical thread targets', async () => {
		const message = (id: string, threadId = id, alsoInChannel = false) => ({
			id,
			conversation_id: 'c-1',
			thread_id: threadId,
			also_in_channel: alsoInChannel,
			sender_employee_id: 'm-2',
			body: id,
			attachments: [{ id, filename: `${id}.pdf`, mime_type: 'application/pdf', byte_count: 21 }],
			created_at: '2026-11-25T14:00:00Z'
		});
		const officeMessages = [
			message('old-root'),
			message('same-root-post', 'old-root', true),
			message('channel-post', 'outside-page', true),
			...Array.from({ length: 40 }, (_, i) => message(`reply-${i}`, 'old-root'))
		];
		const submit = vi.fn(async (_path: string, body: unknown) => {
			const params = body as { top_level_only?: boolean; limit: number };
			const matching = params.top_level_only
				? officeMessages.filter((msg) => msg.id === msg.thread_id || msg.also_in_channel)
				: officeMessages;
			return {
				status: 200,
				body: { ok: true, result: { messages: matching.slice(-params.limit) } }
			};
		});
		const api = createHttpActivityApi({
			http: {
				read: async () => ({
					status: 200,
					body: {
						ok: true,
						result: { conversations: [{ id: 'c-1', last_message_id: 'reply-39' }] }
					}
				}),
				submit
			},
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: { queue: async () => ({ rows: [] }) as never },
			inboxApi: { list: async () => [] }
		});

		const page = await api.feed('org-1', { kind: 'all' }, 20);
		expect(submit).toHaveBeenCalledWith(
			'/api/v1/organizations/org-1/chat/messages/list',
			{ conversation: 'c-1', top_level_only: true, limit: 30 },
			expect.any(AbortSignal),
			{ retainRefusalOnCancel: true }
		);
		const entries = deriveStreamEntries(SNAPSHOT, page.rows, [], [], new Map(), new Set(), 'm-1');
		expect(entries).toMatchObject([
			{
				id: 'chat:old-root',
				href: '/chat?c=c-1&m=old-root&thread=old-root',
				preview: 'old-root',
				attachments: [{ id: 'old-root', filename: 'old-root.pdf' }],
				thread: { id: 'old-root', conversationId: 'c-1' }
			},
			{
				id: 'chat:same-root-post',
				href: '/chat?c=c-1&m=same-root-post&thread=old-root',
				preview: 'same-root-post',
				attachments: [{ id: 'same-root-post', filename: 'same-root-post.pdf' }],
				thread: { id: 'old-root', conversationId: 'c-1' }
			},
			{
				id: 'chat:channel-post',
				href: '/chat?c=c-1&m=channel-post&thread=outside-page',
				preview: 'channel-post',
				thread: { id: 'outside-page', conversationId: 'c-1' }
			}
		]);
		await api.thread('org-1', entries[1].thread!);
		expect(submit.mock.lastCall?.[1]).toMatchObject({ conversation: 'c-1', thread_id: 'old-root' });
	});

	it('notifies only the selected organization about chat invalidation alongside feed reconciliation', async () => {
		let triggerSse: ((invalidatesChat?: boolean) => void) | undefined;
		const api = createHttpActivityApi({
			http: {
				read: async () => ({ status: 200, body: { ok: true, result: { conversations: [] } } }),
				submit: vi.fn()
			},
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: { queue: async () => ({ rows: [] }) as never },
			inboxApi: { list: async () => [] },
			subscribe: (_orgId, _positions, cb) => {
				triggerSse = cb;
				return () => {};
			}
		});
		const onChange = vi.fn();
		const stop = await api.subscribe('org-1', undefined, onChange);
		const ownThread = vi.fn();
		const otherThread = vi.fn();
		const unwatchOwn = api.onThreadInvalidated('org-1', ownThread);
		const unwatchOther = api.onThreadInvalidated('org-2', otherThread);
		triggerSse?.(false);
		expect(ownThread).not.toHaveBeenCalled();
		triggerSse?.(true);
		expect(ownThread).toHaveBeenCalledOnce();
		expect(otherThread).not.toHaveBeenCalled();
		expect(onChange).toHaveBeenCalledTimes(2);
		unwatchOwn();
		unwatchOther();
		triggerSse?.(true);
		expect(ownThread).toHaveBeenCalledOnce();
		stop();
	});

	it('passes a backward cursor and AbortSignal on the same canonical thread', async () => {
		const message = (id: string) => ({
			id,
			conversation_id: 'c-1',
			thread_id: 'root',
			sender_employee_id: 'm-2',
			created_at: '2026-11-25T14:00:00Z'
		});
		const submit = vi.fn(async (_path: string, body: unknown, signal?: AbortSignal) => {
			signal?.throwIfAborted();
			const { cursor } = body as { cursor?: number };
			return {
				status: 200,
				body: {
					ok: true,
					result:
						cursor === undefined
							? { messages: [message('reply')], next_cursor: 51, next_after_id: 'forward' }
							: {
									messages: [
										message('root'),
										message('root'),
										{ ...message('other'), thread_id: 'other' }
									],
									next_cursor: cursor
								}
				}
			};
		});
		const api = createHttpActivityApi({
			http: {
				read: async () => ({
					status: 200,
					body: { ok: true, result: { conversations: [{ id: 'c-1', is_member: false }] } }
				}),
				submit
			},
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: { queue: async () => ({ rows: [] }) as never },
			inboxApi: { list: async () => [] }
		});
		const target = { conversationId: 'c-1', id: 'root' };
		const { signal } = new AbortController();
		const first = await api.thread('org-1', target, signal);
		expect(first.nextCursor).toBe(51);
		expect(first.messages.map(({ id }) => id)).toEqual(['reply']);
		const older = await api.thread('org-1', target, signal, first.nextCursor);
		expect(submit.mock.calls).toEqual([
			[
				'/api/v1/organizations/org-1/chat/messages/list',
				{ conversation: 'c-1', thread_id: 'root', limit: 30 },
				signal,
				{ retainRefusalOnCancel: true }
			],
			[
				'/api/v1/organizations/org-1/chat/messages/list',
				{ conversation: 'c-1', thread_id: 'root', limit: 30, cursor: 51 },
				signal,
				{ retainRefusalOnCancel: true }
			]
		]);
		expect(older.messages.map(({ id }) => id)).toEqual(['root']);
		expect(older.nextCursor).toBeUndefined();
		expect(older.ownerMayReply).toBe(false);
	});

	it('aborts every read a feed starts, down to the HTTP transport, when its signal aborts', async () => {
		const caller = new AbortController();
		const seen: [string, AbortSignal | undefined][] = [];
		const http = {
			read: async (path: string, readSignal?: AbortSignal) => {
				seen.push([`GET ${path}`, readSignal]);
				const result = path.endsWith('/chat/conversations')
					? {
							conversations: [
								{ id: 'c-1', kind: 'channel', members: [member('m-1')], is_member: true }
							]
						}
					: { items: [] };
				return { status: 200, body: { ok: true, result } };
			},
			submit: async (path: string, _body: unknown, submitSignal?: AbortSignal) => {
				seen.push([`POST ${path}`, submitSignal]);
				return { status: 200, body: { ok: true, result: { messages: [], items: [] } } };
			}
		};
		const api = createHttpActivityApi({
			http,
			orgApi: {
				view: async (_id, viewSignal) => {
					seen.push(['organization view', viewSignal]);
					return { snapshot: SNAPSHOT } as never;
				}
			},
			workItemsApi: {
				queue: (_id, _scope, queueSignal) => {
					seen.push(['work queue', queueSignal]);
					return new Promise<never>((_, reject) =>
						queueSignal?.addEventListener('abort', () => reject(queueSignal.reason))
					);
				}
			},
			inboxApi: createHttpInboxApi({ http })
		});

		const pending = api.feed('org-1', { kind: 'all' }, 50, caller.signal);
		await vi.waitFor(() =>
			expect(seen.map(([label]) => label)).toEqual(
				expect.arrayContaining([
					'organization view',
					'work queue',
					'GET /api/v1/organizations/org-1/inbox',
					'GET /api/v1/organizations/org-1/chat/conversations',
					'POST /api/v1/organizations/org-1/chat/messages/list'
				])
			)
		);
		caller.abort();
		await expect(pending).rejects.toThrow();
		for (const [label, forwarded] of seen) expect(forwarded?.aborted, label).toBe(true);
	});

	it('serves the main and Decisions feeds started in one task from one collection', async () => {
		const view = vi.fn(async () => ({ snapshot: SNAPSHOT }) as never);
		const api = createHttpActivityApi({
			http: {
				read: async () => ({ status: 200, body: { ok: true, result: { conversations: [] } } }),
				submit: async () => ({ status: 200, body: { ok: true, result: { messages: [] } } })
			},
			orgApi: { view },
			workItemsApi: { queue: async () => ({ rows: [TASK_ROW] }) as never },
			inboxApi: { list: async () => [INBOX_ITEM] }
		});
		const main = new AbortController();
		const [all, decisions] = await Promise.all([
			api.feed('org-1', { kind: 'all' }, 50, main.signal),
			api.feed('org-1', { kind: 'decision' }, 50, new AbortController().signal)
		]);
		expect(view).toHaveBeenCalledOnce();
		expect(all.rows.map(({ id }) => id)).toEqual(['work:task-1:2']);
		expect(decisions.rows.map(({ id }) => id)).toEqual(['inbox:in-1']);

		await api.feed('org-1', { kind: 'all' }, 50);
		expect(view).toHaveBeenCalledTimes(2);
	});

	it.each([403, 404, 503])(
		'exposes only definitive inventory refusals as denial evidence (HTTP %s)',
		async (status) => {
			const submit = vi.fn();
			const api = createHttpActivityApi({
				http: {
					read: async () => ({ status, body: { ok: false } }),
					submit
				},
				orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
				workItemsApi: { queue: async () => ({ rows: [TASK_ROW] }) as never },
				inboxApi: {
					list: async () => [
						{
							...INBOX_ITEM,
							kind: 'question',
							open: { path: '/chat?c=c-1&m=msg-1', label: 'Open' }
						}
					]
				}
			});

			const page = await api.feed('org-1', { kind: 'all' }, 50);
			expect(page.authorizedConversationIds).toBeUndefined();
			expect(page.inventoryDenied).toBe(status === 503 ? undefined : true);
			expect(page.sources.messaging).toBe('not-connected');
			expect(page.rows.map(({ id }) => id)).toEqual(
				status === 503 ? ['inbox:in-1', 'work:task-1:2'] : ['work:task-1:2']
			);
			expect(submit).not.toHaveBeenCalled();
		}
	);

	it.each([
		{ source: 'inbox', status: 403 },
		{ source: 'inbox', status: 404 },
		{ source: 'inventory', status: 403 },
		{ source: 'history', status: 404 }
	] as const)('delivers $source HTTP $status while Work is pending', async ({ source, status }) => {
		const pendingWork = Promise.withResolvers<void>();
		const http = {
			read: async (path: string) => {
				if (path.endsWith('/inbox')) return { status: source === 'inbox' ? status : 503, body: {} };
				if (source === 'inventory') return { status, body: {} };
				const conversations = source === 'history' ? [{ id: 'conv' }] : [];
				return { status: 200, body: { result: { conversations } } };
			},
			submit: async () => ({ status, body: {} })
		};
		const api = createHttpActivityApi({
			http,
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: {
				queue: async () => {
					await pendingWork.promise;
					return { rows: [TASK_ROW] } as never;
				}
			},
			inboxApi: createHttpInboxApi({ http })
		});
		const onInboxRefusal = vi.fn();
		const onChatAccess = vi.fn();
		const feed = api.feed('org-1', { kind: 'all' }, 50, undefined, onInboxRefusal, onChatAccess);
		const expected = {
			inbox: [{ inventory: [] }],
			inventory: [{ denied: undefined }],
			history: [{ inventory: ['conv'] }, { denied: 'conv' }]
		};
		try {
			await vi.waitFor(() => {
				expect(onChatAccess.mock.calls.flat()).toEqual(expected[source]);
				if (source === 'inbox')
					expect(onInboxRefusal).toHaveBeenCalledExactlyOnceWith({ references: [], denied: true });
				else expect(onInboxRefusal).not.toHaveBeenCalled();
			});
		} finally {
			pendingWork.resolve();
		}
		const page = await feed;
		expect(page.openMailbox).toBeUndefined();
		expect(page.rows.map(({ id }) => id)).toEqual(['work:task-1:2']);
	});

	it.each([403, 404, 503])(
		'propagates actual Inbox HTTP %s independently of Chat',
		async (status) => {
			const http = {
				read: async (path: string) =>
					path.endsWith('/inbox')
						? { status, body: {} }
						: { status: 200, body: { result: { conversations: [] } } },
				submit: vi.fn()
			};
			const api = createHttpActivityApi({
				http,
				orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
				workItemsApi: { queue: async () => ({ rows: [TASK_ROW] }) as never },
				inboxApi: createHttpInboxApi({ http })
			});
			const page = await api.feed('org-1', { kind: 'all' }, 50);
			expect(page.openMailbox).toEqual(
				status === 503 ? undefined : { references: [], denied: true }
			);
			expect(page.rows.map(({ id }) => id)).toEqual(['work:task-1:2']);
		}
	);

	it.each([
		{ endpoint: 'inventory', status: 403, sessionChanges: false },
		{ endpoint: 'messages', status: 404, sessionChanges: false },
		{ endpoint: 'messages', status: 403, sessionChanges: true }
	])(
		'retains a cancelled $endpoint refusal only in the captured session',
		async ({ endpoint, status, sessionChanges }) => {
			const readingBody = Promise.withResolvers<void>();
			const abort = new AbortController();
			let generation = 1;
			let outage = false;
			const send = createJsonHttp({
				origin: 'http://localhost:4173',
				timeoutMs: 2000,
				maxRequestBytes: 1000,
				maxResponseBytes: 1000,
				fetch: async () =>
					outage
						? Response.json({}, { status: 503 })
						: new Response(
								new ReadableStream({ pull: () => readingBody.resolve() }, { highWaterMark: 0 }),
								{ status, headers: { 'Content-Type': 'application/json' } }
							)
			});
			const json = createSessionJsonRequests((request) =>
				send({ ...request, proof: 'opaque-proof' })
			);
			const api = createHttpActivityApi({
				http: {
					read: (path, signal, options) =>
						endpoint === 'inventory'
							? json.read(path, signal, options)
							: Promise.resolve({
									status: 200,
									body: { result: { conversations: [{ id: 'conv' }] } }
								}),
					submit: (path, body, signal, options) => json.submit(path, body, signal, options)
				},
				orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
				workItemsApi: { queue: async () => ({ rows: [] }) as never },
				inboxApi: { list: async () => [] },
				sessionGeneration: () => generation
			});
			const denied = vi.fn();
			const target = { conversationId: 'conv', id: 'root' };
			const refused = api.thread('org-1', target, abort.signal, undefined, denied);
			const rejected = expect(refused).rejects.toHaveProperty('name', 'AbortError');
			await readingBody.promise;
			if (sessionChanges) generation++;
			outage = true;
			abort.abort();
			await expect(api.thread('org-1', target, undefined, 51, denied)).rejects.toMatchObject({
				code: 'unavailable'
			});
			await rejected;
			expect(denied).toHaveBeenCalledTimes(sessionChanges ? 0 : 1);
		}
	);

	it.each([{ sessionChanges: false }, { sessionChanges: true }])(
		'delivers a cancelled Inbox refusal the transport kept only in the captured session (session changes: $sessionChanges)',
		async ({ sessionChanges }) => {
			const readingBody = Promise.withResolvers<void>();
			const abort = new AbortController();
			let generation = 1;
			const send = createJsonHttp({
				origin: 'http://localhost:4173',
				timeoutMs: 2000,
				maxRequestBytes: 1000,
				maxResponseBytes: 1000,
				fetch: async () =>
					new Response(
						new ReadableStream({ pull: () => readingBody.resolve() }, { highWaterMark: 0 }),
						{ status: 403, headers: { 'Content-Type': 'application/json' } }
					)
			});
			const json = createSessionJsonRequests((request) =>
				send({ ...request, proof: 'opaque-proof' })
			);
			const api = createHttpActivityApi({
				http: {
					read: async () => ({ status: 200, body: { result: { conversations: [] } } }),
					submit: vi.fn()
				},
				orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
				workItemsApi: { queue: async () => ({ rows: [] }) as never },
				inboxApi: createHttpInboxApi({
					http: {
						read: (path, signal, options) => json.read(path, signal, options),
						submit: vi.fn()
					}
				}),
				sessionGeneration: () => generation
			});
			const onOpenMailboxDenied = vi.fn();
			const feed = api.feed('org-1', { kind: 'all' }, 50, abort.signal, onOpenMailboxDenied);
			const rejected = expect(feed).rejects.toHaveProperty('name', 'AbortError');
			await readingBody.promise;
			if (sessionChanges) generation++;
			abort.abort();
			await rejected;
			expect(onOpenMailboxDenied.mock.calls).toEqual(
				sessionChanges ? [] : [[{ references: [], denied: true }]]
			);
		}
	);

	it('does not deliver an earlier session refusal as a current view error', async () => {
		const refusal = Promise.withResolvers<{ status: number; body: unknown }>();
		let generation = 1;
		const read = vi.fn(() => refusal.promise);
		const api = createHttpActivityApi({
			http: { read, submit: vi.fn() },
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: { queue: async () => ({ rows: [] }) as never },
			inboxApi: { list: async () => [] },
			sessionGeneration: () => generation
		});
		const denied = vi.fn();
		const pending = api.thread(
			'org-1',
			{ conversationId: 'conv', id: 'root' },
			undefined,
			undefined,
			denied
		);
		const stale = expect(pending).rejects.toMatchObject({ code: 'unavailable' });
		await vi.waitFor(() => expect(read).toHaveBeenCalledOnce());
		generation++;
		refusal.resolve({ status: 403, body: { error: { code: 'not_authorized' } } });
		await stale;
		expect(denied).not.toHaveBeenCalled();
	});

	it('degrades gracefully when messaging fails and invalidates on SSE', async () => {
		let rows: TaskRow[] = [TASK_ROW];
		let triggerSse: (() => void) | undefined;
		const api = createHttpActivityApi({
			http: {
				read: async () => Promise.reject(new Error('offline')),
				submit: async () => Promise.reject(new Error('offline'))
			},
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: {
				queue: async () =>
					({
						rows,
						viewer: { employee: null, teamIds: [], owner: true, admin: true },
						needsMeSources: []
					}) as never
			},
			inboxApi: { list: async () => [] },
			subscribe: (_orgId, _positions, cb) => {
				triggerSse = cb;
				return () => {};
			}
		});

		const page = await api.feed('org-1', { kind: 'all' }, 50);
		expect(page.sources.messaging).toBe('not-connected');
		expect(page.rows).toHaveLength(1);

		const onChange = vi.fn();
		const stop = await api.subscribe('org-1', undefined, onChange);
		rows = [TASK_ROW, { ...TASK_ROW, id: 'task-2', ref: 'T-A2', revision: 1 }];
		triggerSse?.();
		expect(onChange).toHaveBeenCalledOnce();
		const updated = await api.feed('org-1', { kind: 'all' }, 50);
		expect(updated.rows.map(({ id }) => id)).toContain('work:task-2:1');
		expect(updated.authorizedConversationIds).toBeUndefined();
		stop();
	});
});

describe('Activity feed positions', () => {
	it('start from the org view and the earliest messaging position of the shown sources', async () => {
		const conversations = { conversations: [], messaging_position: { incarnation: 'b', seq: 3 } };
		const api = createHttpActivityApi({
			http: {
				read: async () => ({ status: 200, body: { result: conversations } }),
				submit: async () => ({ status: 200, body: { result: { messages: [] } } })
			},
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: { queue: async () => ({ rows: [] }) as never },
			inboxApi: {
				list: async (_id, _signal, _open, _snoozed, onPositions) => {
					onPositions?.({ messaging: { incarnation: 'b', seq: 7 } });
					return [];
				}
			}
		});
		const page = await api.feed('org-1', { kind: 'all' }, 50);
		expect(page.positions).toEqual({
			org: { epoch: 1, seq: 5 },
			messaging: { incarnation: 'b', seq: 3 }
		});
	});

	it('preserves stored offboarded names in DM titles, threads, and work rows without exposing raw UUIDs (TASK-438)', async () => {
		const FORMER_UUID = '99153d0c-4e12-7c9b-915c-ab6f55197b4d';
		const UNKNOWN_UUID = '99253d0c-4e12-7c9b-915c-ab6f55197b4e';
		const api = createHttpActivityApi({
			http: {
				read: async () => ({
					status: 200,
					body: {
						result: {
							conversations: [
								{ id: 'c-1', kind: 'dm', members: ['m-1', FORMER_UUID] },
								{ id: 'c-2', kind: 'dm', members: ['m-1', UNKNOWN_UUID] }
							]
						}
					}
				}),
				submit: async (_path, body) => {
					const conv = (body as { conversation?: string })?.conversation;
					return {
						status: 200,
						body: {
							result: {
								messages:
									conv === 'c-2'
										? [
												{
													id: 'm-unknown',
													conversation_id: 'c-2',
													sender_employee_id: UNKNOWN_UUID,
													body: 'No stored name anywhere',
													created_at: '2026-11-20T08:00:00Z'
												}
											]
										: [
												{
													id: 'm-named',
													conversation_id: 'c-1',
													sender_employee_id: FORMER_UUID,
													sender_display_name: 'Tess Admin',
													body: 'Historical message',
													created_at: '2026-11-20T10:00:00Z'
												},
												{
													id: 'm-sibling',
													conversation_id: 'c-1',
													sender_employee_id: FORMER_UUID,
													body: 'Sibling message without stored name',
													created_at: '2026-11-20T09:00:00Z'
												}
											]
							}
						}
					};
				}
			},
			orgApi: { view: async () => ({ snapshot: SNAPSHOT }) as never },
			workItemsApi: {
				queue: async () =>
					({
						rows: [
							{
								id: 'w-1',
								ref: 'T-A1',
								type: 'task',
								title: 'Historical work item',
								status: 'done',
								revision: 1,
								createdAt: '2026-11-20T07:00:00Z',
								updatedAt: '2026-11-20T07:00:00Z',
								team: { id: 't-1', name: 'Core' },
								reporter: { id: UNKNOWN_UUID, name: UNKNOWN_UUID, kind: 'agent' },
								assignee: { id: UNKNOWN_UUID, name: UNKNOWN_UUID, kind: 'agent' }
							}
						]
					}) as never
			},
			inboxApi: { list: async () => [] },
			viewerId: () => 'm-1'
		});

		const page = await api.feed('org-1', { kind: 'all' }, 50);
		const byId = new Map(page.rows.map((r) => [r.id, r]));
		expect(byId.get('chat:m-named')?.actor.name).toBe('Tess Admin');
		expect(byId.get('chat:m-named')?.text).toContain('Tess Admin');
		expect(byId.get('chat:m-named')?.text).not.toContain('Former member');
		expect(byId.get('chat:m-named')?.thread?.with).toContain('Tess Admin');
		expect(byId.get('chat:m-sibling')?.actor.name).toBe('Tess Admin');
		expect(byId.get('chat:m-unknown')?.actor.name).toBe('Former member');
		expect(byId.get('chat:m-unknown')?.text).not.toContain(UNKNOWN_UUID);
		expect(byId.get('work:w-1:1')?.actor.name).toBe('Former member');
		expect(byId.get('work:w-1:1')?.actor.name).not.toContain(UNKNOWN_UUID);

		const thread = await api.thread('org-1', { id: 'm-named', conversationId: 'c-1' });
		expect(thread.counterpart.name).toBe('Tess Admin');
	});
});
