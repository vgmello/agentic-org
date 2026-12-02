import { describe, expect, it, vi } from 'vitest';
import type {
	ActivityChatAccess,
	ActivityFeedResult,
	ActivityPage,
	ActivityQuery,
	ActivityRow
} from '$lib/modules/activity/types';
import type { InboxItem, OpenMailboxCoverage, SnoozedChatCoverage } from '$lib/modules/inbox';
import { createSessionJsonRequests } from '$lib/platform/auth/session-http-helpers';
import { createJsonHttp } from '$lib/platform/http/json-http';
import type { OrgSnapshot } from '$lib/proto';
import { createHttpActivityApi } from '../../http-api';
import { ActivityFeedController } from './activity-feed-controller.svelte';

function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (reason?: unknown) => void;
	const promise = new Promise<T>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}

function sampleRow(id: string): ActivityRow {
	return {
		id,
		kind: 'work',
		action: 'task-done',
		actor: { id: 'm1', name: 'Ada', kind: 'agent' },
		text: `Finished ${id}`,
		projectIds: [],
		teamIds: [],
		memberIds: [],
		at: '2026-11-26T10:00:00Z'
	};
}

describe('ActivityFeedController race & disposal guards', () => {
	it('ignores stale in-flight feed responses after an organization switch', async () => {
		let currentOrg = 'org-a';
		const reqA = deferred<{ rows: ActivityRow[]; more: number }>();
		const reqB = deferred<{ rows: ActivityRow[]; more: number }>();

		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: (id) => (id === 'org-a' ? reqA.promise : reqB.promise)
			},
			inboxApi: { list: async () => [] },
			getOrganizationId: () => currentOrg,
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});

		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		currentOrg = 'org-b';
		ctrl.resetMainScope();
		ctrl.fetchMainFeed('org-b', { kind: 'all' }, true);

		reqB.resolve({ rows: [sampleRow('b-1')], more: 0 });
		await Promise.resolve();
		await Promise.resolve();
		expect(ctrl.activityRows?.map((r) => r.id)).toEqual(['b-1']);

		// Late stale response from org-a must be dropped.
		reqA.resolve({ rows: [sampleRow('a-stale')], more: 5 });
		await Promise.resolve();
		await Promise.resolve();
		expect(ctrl.activityRows?.map((r) => r.id)).toEqual(['b-1']);
		expect(ctrl.feedMore).toBe(0);
	});

	it('reconciles live denial and regrant across Activity and Inbox without accepting in-flight evidence', async () => {
		const target = { id: 'root', conversationId: 'conv', with: 'Channel' };
		const denied: ActivityRow = {
			...sampleRow('chat:denied'),
			kind: 'conversation',
			thread: target
		};
		const sibling = { ...denied, id: 'chat:sibling', thread: { ...target, id: 'other-root' } };
		const inboxRow = {
			...sampleRow('inbox-linked'),
			kind: 'decision' as const,
			conversationId: 'conv'
		};
		const otherConversation = {
			...denied,
			id: 'chat:other',
			thread: { ...target, conversationId: 'other' }
		};
		const rows = [denied, sibling, otherConversation];
		const granted = ['conv', 'other'];
		let source = Promise.resolve({
			rows,
			more: 0,
			authorizedConversationIds: granted as string[] | undefined
		});
		const decision = deferred<Awaited<typeof source>>();
		const inboxItem = {
			id: 'linked',
			kind: 'decision' as const,
			source: 'Chat ask',
			title: 'Linked',
			who: denied.actor,
			why: 'Linked preview',
			created_at: denied.at,
			actions: [],
			state: 'open' as const,
			open: { path: '/chat?c=conv&m=ask', label: 'Chat' }
		};
		const nonChat = {
			...inboxItem,
			id: 'work-inbox',
			open: { path: '/work?c=conv', label: 'Work' }
		};
		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: (_id, query) => (query.kind === 'decision' ? decision.promise : source)
			},
			inboxApi: { list: async () => [inboxItem, nonChat] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		await source;
		await Promise.resolve();
		expect(ctrl.activityRows).toEqual(rows);
		expect(ctrl.directInboxItems?.map(({ id }) => id)).toEqual(['linked', 'work-inbox']);

		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
		source = Promise.resolve({ rows: [], more: 0, authorizedConversationIds: ['other'] });
		ctrl.onActivityChanged('org-a');
		await source;
		expect(ctrl.activityRows).toEqual([otherConversation]);
		expect(ctrl.directInboxItems).toEqual([nonChat]);

		decision.resolve({ rows: [inboxRow], more: 0, authorizedConversationIds: granted });
		await decision.promise;
		expect(ctrl.decisionRows).toEqual([]);
		expect(ctrl.activityRows).toEqual([otherConversation]);

		source = Promise.resolve({ rows, more: 0, authorizedConversationIds: undefined });
		ctrl.onActivityChanged('org-a');
		await source;
		expect(ctrl.activityRows).toEqual([otherConversation]);

		const fresh = { ...denied, preview: 'Fresh after regrant' };
		source = Promise.resolve({
			rows: [fresh, sibling],
			more: 0,
			authorizedConversationIds: granted
		});
		ctrl.onActivityChanged('org-a');
		await source;
		await Promise.resolve();
		expect(ctrl.activityRows).toHaveLength(3);
		expect(ctrl.activityRows).toEqual(expect.arrayContaining([fresh, sibling, otherConversation]));
		expect(ctrl.directInboxItems?.map(({ id }) => id)).toEqual(['linked', 'work-inbox']);
	});

	it('prunes an early Chat refusal without dropping unrelated authorized rows or replaying the refusal', async () => {
		const target = { id: 'root', conversationId: 'conv', with: 'Channel' };
		const chat: ActivityRow = { ...sampleRow('chat'), kind: 'conversation', thread: target };
		const sibling = { ...chat, id: 'other', thread: { ...target, conversationId: 'other' } };
		const visible = {
			rows: [chat, sibling],
			more: 0,
			authorizedConversationIds: ['conv', 'other']
		};
		const blocked = {
			rows: [sibling],
			more: 0,
			authorizedConversationIds: ['other'],
			deniedConversationIds: ['conv']
		};
		let source = Promise.resolve<ActivityFeedResult>(visible);
		let observe: ((observation: ActivityChatAccess) => void) | undefined;
		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: (_id, _query, _limit, _signal, _onInboxDenied, onChatAccess) => {
					observe = onChatAccess;
					return source;
				}
			},
			inboxApi: { list: async () => [] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => true,
			refreshShell: async () => undefined
		});
		const cold = deferred<ActivityFeedResult>();
		source = cold.promise;
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		observe?.({ denied: 'conv' });
		cold.resolve(blocked);
		await source;
		expect(ctrl.activityRows).toEqual([sibling]);

		source = Promise.resolve(visible);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		await source;
		expect(ctrl.activityRows).toEqual(visible.rows);

		const first = deferred<ActivityFeedResult>();
		source = first.promise;
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		observe?.({ inventory: ['other', 'new'] });
		expect(ctrl.activityRows).toEqual([sibling]);
		expect(ctrl.allowsConversation('new')).toBe(false);
		const newlyGranted = { ...sibling, id: 'new', thread: { ...target, conversationId: 'new' } };
		first.resolve({
			...blocked,
			rows: [sibling, newlyGranted],
			authorizedConversationIds: ['other', 'new']
		});
		await source;
		expect(ctrl.activityRows).toEqual([sibling, newlyGranted]);

		const later = deferred<ActivityFeedResult>();
		source = later.promise;
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
		const earlierObservation = observe;
		earlierObservation?.({ denied: 'conv' });
		ctrl.denyConversation('org-a', 'other');
		source = Promise.resolve(visible);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		await source;
		expect(ctrl.activityRows).toEqual(visible.rows);
		earlierObservation?.({ inventory: [] });
		expect(ctrl.activityRows).toEqual(visible.rows);
		later.resolve(blocked);
		await later.promise;
		expect(ctrl.activityRows).toEqual(visible.rows);
		expect(ctrl.decisionRows).toEqual([]);
	});

	it('fences history for a cold conversation omitted before its first render and later regranted', async () => {
		const row: ActivityRow = {
			...sampleRow('old'),
			kind: 'conversation',
			thread: { id: 'root', conversationId: 'conv', with: 'Channel' }
		};
		const old = deferred<ActivityFeedResult>();
		const visible = {
			rows: [{ ...row, id: 'fresh' }],
			more: 0,
			authorizedConversationIds: ['conv']
		};
		const empty = { rows: [], more: 0, authorizedConversationIds: [] };
		let source = old.promise;
		let observe: ((observation: ActivityChatAccess) => void) | undefined;
		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: (_id, _query, _limit, _signal, _onInboxDenied, onChatAccess) => {
					observe = onChatAccess;
					return source;
				}
			},
			inboxApi: { list: async () => [] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => true,
			refreshShell: async () => undefined
		});
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
		observe?.({ inventory: ['conv'] });
		expect(ctrl.allowsConversation('conv')).toBe(false);

		source = Promise.resolve(empty);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		observe?.({ inventory: [] });
		await source;

		source = Promise.resolve(visible);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		observe?.({ inventory: ['conv'] });
		await source;
		expect(ctrl.activityRows).toEqual(visible.rows);

		old.resolve({ rows: [row], more: 0, authorizedConversationIds: ['conv'] });
		await old.promise;
		expect(ctrl.activityRows).toEqual(visible.rows);
		expect(ctrl.decisionRows).toEqual([]);
	});

	it.each(['conversation', 'inventory'])(
		'applies an earlier-started %s denial after a newer listing and fences pending grants',
		async (kind) => {
			const chat: ActivityRow = {
				...sampleRow('chat'),
				kind: 'conversation',
				thread: { id: 'root', conversationId: 'conv', with: 'Channel' }
			};
			const work = sampleRow('work');
			const visible = { rows: [chat, work], more: 0, authorizedConversationIds: ['conv'] };
			const denial = deferred<ActivityFeedResult>();
			const inFlightGrant = deferred<ActivityFeedResult>();
			let source = Promise.resolve<ActivityFeedResult>(visible);
			const ctrl = new ActivityFeedController({
				activityApi: { feed: () => source },
				inboxApi: { list: async () => [] },
				getOrganizationId: () => 'org-a',
				getActiveAllQuery: () => ({ kind: 'all' }),
				getActiveDecisionQuery: () => ({ kind: 'decision' }),
				isDecisionTabActive: () => true,
				refreshShell: async () => undefined
			});

			source = denial.promise;
			ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
			source = Promise.resolve(visible);
			ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
			await source;
			expect(ctrl.activityRows).toEqual([chat, work]);

			source = inFlightGrant.promise;
			ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
			if (kind === 'inventory') ctrl.denyConversation('org-a', 'already-denied');
			denial.resolve({
				rows: [],
				more: 0,
				...(kind === 'inventory'
					? { inventoryDenied: true }
					: { authorizedConversationIds: [], deniedConversationIds: ['conv'] })
			});
			await denial.promise;
			expect(ctrl.allowsConversation('conv')).toBe(false);
			expect(ctrl.activityRows).toEqual([work]);

			inFlightGrant.resolve(visible);
			await inFlightGrant.promise;
			expect(ctrl.activityRows).toEqual([work]);

			source = Promise.resolve(visible);
			ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
			await source;
			expect(ctrl.activityRows).toEqual([chat, work]);
		}
	);

	it('withdraws missing message-only Inbox rows without removing uncaptured older samples or Work rows', async () => {
		const reference = 'hq:msg:m1';
		const openMailbox = { reference, createdAtMs: Date.parse('2026-11-26T10:00:00Z') };
		const mailboxRow = {
			...sampleRow(`inbox:${reference}`),
			kind: 'conversation' as const,
			openMailbox,
			href: { path: '/chat?m=m1', label: 'Open in Chat' }
		};
		const old = {
			...mailboxRow,
			id: 'inbox:hq:msg:m0',
			openMailbox: { reference: 'hq:msg:m0', createdAtMs: openMailbox.createdAtMs - 1 }
		};
		const work = sampleRow('work');
		const oldFlight = deferred<Pick<ActivityPage, 'rows' | 'more' | 'openMailbox'>>();
		let source: Pick<ActivityPage, 'rows' | 'more' | 'openMailbox'> = {
			rows: [mailboxRow, old, work],
			more: 0,
			openMailbox: { references: [reference, old.openMailbox.reference] }
		};
		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: async (_id, query) => (query.kind === 'decision' ? oldFlight.promise : source)
			},
			inboxApi: { list: async () => [] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		await vi.waitFor(() => expect(ctrl.activityRows).toHaveLength(3));
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);

		source = { rows: [work], more: 0 };
		ctrl.onActivityChanged('org-a');
		await Promise.resolve();
		expect(ctrl.activityRows).toHaveLength(3);

		source = {
			rows: [work],
			more: 0,
			openMailbox: { references: [], coveredAfterMs: openMailbox.createdAtMs - 1 }
		};
		ctrl.onActivityChanged('org-a');
		await vi.waitFor(() => expect(ctrl.activityRows).toHaveLength(2));
		expect(ctrl.activityRows).toEqual(expect.arrayContaining([old, work]));

		oldFlight.resolve({
			rows: [{ ...mailboxRow, kind: 'decision' }],
			more: 0,
			openMailbox: { references: [reference] }
		});
		await vi.waitFor(() => expect(ctrl.decisionRows).toEqual([]));
	});

	it.each(['feed', 'direct'])(
		'applies a definitive owner Inbox refusal from the %s during overlapping reads',
		async (via) => {
			const reference = 'hq:msg:m1';
			const coverage = { references: [reference] };
			const mailboxRow = {
				...sampleRow(`inbox:${reference}`),
				kind: 'conversation' as const,
				openMailbox: { reference },
				fromOpenInbox: true as const,
				href: { path: '/chat?m=m1', label: 'Open' }
			};
			const work = sampleRow('work');
			const reviewRow = { ...sampleRow('inbox:hq:review:r1'), fromOpenInbox: true as const };
			const approvalRow = { ...sampleRow('inbox:hq:tool:p1'), fromOpenInbox: true as const };
			const rows = [mailboxRow, reviewRow, approvalRow, work];
			const visible = { rows, more: 0, openMailbox: coverage };
			const mailbox: InboxItem = {
				id: reference,
				kind: 'question',
				source: 'Chat',
				title: 'Cached message',
				who: mailboxRow.actor,
				why: 'Preview',
				created_at: mailboxRow.at,
				actions: [],
				state: 'open',
				fromOpenInbox: true
			};
			const review = { ...mailbox, id: 'hq:review:r1', title: 'Private review' };
			const approval = { ...mailbox, id: 'hq:tool:p1', title: 'Private tool approval' };
			const unrelated = { ...mailbox, id: 'external:auth:a1', fromOpenInbox: undefined };
			const items = [mailbox, review, approval, unrelated];
			const deny = deferred<void>();
			const pending = deferred<ActivityFeedResult>();
			const deniedFeed = deferred<ActivityFeedResult>();
			const pendingDirect = deferred<InboxItem[]>();
			const refused = { references: [], denied: true };
			let directRefusal = false;
			let directSource = Promise.resolve(items);
			let source = Promise.resolve<ActivityFeedResult>(visible);
			const ctrl = new ActivityFeedController({
				activityApi: {
					feed: async (_id, query, _limit, _signal, onMailboxDenied) => {
						if (query.kind !== 'decision') return source;
						await deny.promise;
						onMailboxDenied?.(refused);
						return deniedFeed.promise;
					}
				},
				inboxApi: {
					list: async (_id, _signal, onMailbox) => {
						if (directRefusal) {
							await deny.promise;
							onMailbox?.(refused);
							throw new Error('Inbox access revoked');
						}
						onMailbox?.(coverage);
						return directSource;
					}
				},
				getOrganizationId: () => 'org-a',
				getActiveAllQuery: () => ({ kind: 'all' }),
				getActiveDecisionQuery: () => ({ kind: 'decision' }),
				isDecisionTabActive: () => true,
				refreshShell: async () => undefined
			});
			ctrl.fetchInbox('org-a', true);
			ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
			await vi.waitFor(() => {
				expect(ctrl.activityRows).toEqual(rows);
				expect(ctrl.directInboxItems).toEqual(items);
			});
			if (via === 'direct') {
				directRefusal = true;
				ctrl.fetchInbox('org-a', false);
			} else {
				directSource = pendingDirect.promise;
				ctrl.fetchInbox('org-a', false);
				ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
			}
			source = pending.promise;
			ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
			deny.resolve();
			await vi.waitFor(() => {
				expect(ctrl.activityRows).toEqual([work]);
				expect(ctrl.directInboxItems).toEqual([unrelated]);
			});
			const refreshedWork = { ...work, text: 'Independently refreshed Work' };
			const refreshedExternal = { ...unrelated, title: 'Independently refreshed approval' };
			pending.resolve({ ...visible, rows: [mailboxRow, reviewRow, approvalRow, refreshedWork] });
			pendingDirect.resolve([mailbox, review, approval, refreshedExternal]);
			await vi.waitFor(() => {
				expect(ctrl.activityRows).toEqual([refreshedWork]);
				expect(ctrl.directInboxItems).toEqual([via === 'feed' ? refreshedExternal : unrelated]);
			});

			source = Promise.resolve(visible);
			ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
			await vi.waitFor(() => expect(ctrl.activityRows).toEqual(rows));
			if (via === 'feed') {
				deniedFeed.resolve({ rows: [], more: 0 });
				await vi.waitFor(() => expect(ctrl.decisionPhase).toBe('ready'));
				expect(ctrl.activityRows).toEqual(rows);
			}
		}
	);

	it('prunes only absent Snoozed Inbox projections and fences older Decision rows', async () => {
		const history: ActivityRow = {
			...sampleRow('chat:m1'),
			kind: 'conversation',
			thread: { id: 'm1', conversationId: 'conv', with: 'Channel' }
		};
		const snoozedItem: InboxItem = {
			id: 'chat:msg:m1',
			kind: 'question',
			source: 'Chat ask',
			title: 'Snoozed decision',
			who: history.actor,
			why: 'Preview',
			created_at: history.at,
			actions: [],
			state: 'snoozed',
			snoozedChatMessageId: 'm1',
			open: { path: '/chat?c=conv&m=m1', label: 'Open in Chat' }
		};
		const nonChat = {
			...snoozedItem,
			id: 'hq:review:r1',
			source: 'Review',
			open: undefined,
			snoozedChatMessageId: undefined
		};
		const snoozed: ActivityRow = {
			...sampleRow('inbox:chat:msg:m1'),
			kind: 'conversation',
			conversationId: 'conv',
			snoozedChatMessageId: 'm1'
		};
		const retained = {
			...snoozed,
			id: 'inbox:hq:msg:m2',
			snoozedChatMessageId: 'm2',
			at: '2026-11-26T09:00:00Z'
		};
		const decisionSnoozed: ActivityRow = {
			...snoozed,
			id: 'inbox:chat:msg:m3',
			kind: 'decision',
			snoozedChatMessageId: 'm3'
		};
		const nonChatRow = {
			...decisionSnoozed,
			id: 'inbox:hq:review:r1',
			snoozedChatMessageId: undefined
		};
		const visible = { more: 0, authorizedConversationIds: ['conv'] };
		let inboxResult: { items: InboxItem[]; snoozedChat?: SnoozedChatCoverage } = {
			items: [snoozedItem, nonChat]
		};
		let mainResult: ActivityFeedResult | Promise<ActivityFeedResult> = {
			...visible,
			rows: [history, snoozed, retained]
		};
		let decisionResult = Promise.resolve<ActivityFeedResult>({
			...visible,
			rows: [decisionSnoozed, nonChatRow]
		});
		const ctrl = new ActivityFeedController({
			activityApi: {
				feed: (_id, query) =>
					query.kind === 'decision' ? decisionResult : Promise.resolve(mainResult)
			},
			inboxApi: {
				list: async (_id, _signal, _open, onSnoozedChat) => {
					onSnoozedChat?.(inboxResult.snoozedChat);
					return inboxResult.items;
				}
			},
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => true,
			refreshShell: async () => undefined
		});
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
		await vi.waitFor(() => expect(ctrl.directInboxItems).toEqual(inboxResult.items));

		const olderOmission = deferred<ActivityFeedResult>();
		decisionResult = olderOmission.promise;
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, false);
		const observed = { ...snoozed, id: 'inbox:chat:msg:m4', snoozedChatMessageId: 'm4' };
		inboxResult = { items: [nonChat] };
		mainResult = { ...visible, rows: [history, observed] };
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		ctrl.fetchInbox('org-a', false);
		await Promise.resolve();
		expect(ctrl.activityRows).toEqual(
			expect.arrayContaining([history, snoozed, retained, observed])
		);
		expect(ctrl.decisionRows).toEqual([decisionSnoozed, nonChatRow]);
		expect(ctrl.directInboxItems).toEqual(expect.arrayContaining([snoozedItem, nonChat]));

		olderOmission.resolve({
			...visible,
			rows: [],
			snoozedChat: { messageIds: [], complete: true }
		});
		await olderOmission.promise;
		expect(ctrl.activityRows).toContain(observed);

		const hiddenOmission = deferred<ActivityFeedResult>();
		mainResult = hiddenOmission.promise;
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		decisionResult = Promise.resolve({
			...visible,
			rows: [nonChatRow],
			snoozedChat: { messageIds: ['m4'], complete: false }
		});
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, false);
		await decisionResult;
		expect(ctrl.decisionRows).not.toContain(observed);

		hiddenOmission.resolve({
			...visible,
			rows: [history],
			snoozedChat: { messageIds: [], complete: true }
		});
		await hiddenOmission.promise;
		expect(ctrl.activityRows).toContain(observed);

		const lateDecision = deferred<ActivityFeedResult>();
		decisionResult = lateDecision.promise;
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, false);
		inboxResult = { items: [nonChat], snoozedChat: { messageIds: ['m2'], complete: true } };
		ctrl.fetchInbox('org-a', false);
		await Promise.resolve();
		expect(ctrl.activityRows).toEqual([history, retained]);
		expect(ctrl.decisionRows).toEqual([nonChatRow]);
		expect(ctrl.directInboxItems).toEqual([nonChat]);

		lateDecision.resolve({
			...visible,
			rows: [decisionSnoozed, nonChatRow],
			snoozedChat: { messageIds: ['m3'], complete: true }
		});
		await lateDecision.promise;
		expect(ctrl.decisionRows).toEqual([nonChatRow]);
		expect(ctrl.activityRows).toEqual([history, retained]);

		mainResult = { ...visible, rows: [history], snoozedChat: { messageIds: [], complete: true } };
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		await Promise.resolve();
		expect(ctrl.activityRows).toEqual([history]);
	});

	it('ignores in-flight responses after dispose()', async () => {
		const req = deferred<{ rows: ActivityRow[]; more: number }>();
		const ctrl = new ActivityFeedController({
			activityApi: { feed: () => req.promise },
			inboxApi: { list: async () => [] },
			getOrganizationId: () => 'org-a',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});

		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		ctrl.dispose();

		req.resolve({ rows: [sampleRow('after-dispose')], more: 0 });
		await Promise.resolve();
		await Promise.resolve();

		expect(ctrl.activityRows).toBeUndefined();
		expect(ctrl.feedPhase).toBe('loading');
	});
});

type Deferred<T> = ReturnType<typeof deferred<T>>;

/** A controller whose every feed and Inbox read stays pending until the test settles it. */
function recordingController() {
	const feeds: {
		query: ActivityQuery;
		signal?: AbortSignal;
		onInboxDenied?: (coverage: OpenMailboxCoverage) => void;
		onChatAccess?: (observation: ActivityChatAccess) => void;
		reply: Deferred<ActivityFeedResult>;
	}[] = [];
	const lists: {
		signal?: AbortSignal;
		onMailbox?: (coverage: OpenMailboxCoverage | undefined) => void;
		reply: Deferred<InboxItem[]>;
	}[] = [];
	const ctrl = new ActivityFeedController({
		activityApi: {
			feed: (_id, query, _limit, signal, onInboxDenied, onChatAccess) => {
				const reply = deferred<ActivityFeedResult>();
				feeds.push({ query, signal, onInboxDenied, onChatAccess, reply });
				return reply.promise;
			}
		},
		inboxApi: {
			list: (_id, signal, onMailbox) => {
				const reply = deferred<InboxItem[]>();
				lists.push({ signal, onMailbox, reply });
				return reply.promise;
			}
		},
		getOrganizationId: () => 'org-a',
		getActiveAllQuery: () => ({ kind: 'all' }),
		getActiveDecisionQuery: () => ({ kind: 'decision' }),
		isDecisionTabActive: () => true,
		refreshShell: async () => undefined
	});
	return { ctrl, feeds, lists };
}

const cancelled = () => new DOMException('The read was cancelled.', 'AbortError');

async function settle() {
	for (let i = 0; i < 6; i += 1) await Promise.resolve();
}

function expectLiveSignal(signal: AbortSignal | undefined) {
	expect(signal).toBeInstanceOf(AbortSignal);
	expect(signal?.aborted).toBe(false);
}

const chatRow: ActivityRow = {
	...sampleRow('chat'),
	kind: 'conversation',
	thread: { id: 'root', conversationId: 'conv', with: 'Channel' }
};
const openInboxItem: InboxItem = {
	id: 'hq:review:r1',
	kind: 'question',
	source: 'Review',
	title: 'Owner Inbox review',
	who: chatRow.actor,
	why: 'Preview',
	created_at: chatRow.at,
	actions: [],
	state: 'open',
	fromOpenInbox: true
};
const externalItem: InboxItem = {
	...openInboxItem,
	id: 'external:auth:a1',
	fromOpenInbox: undefined
};

describe('ActivityFeedController request cancellation', () => {
	it('aborts every forwarded feed and Inbox signal on dispose() and ignores how they settle', async () => {
		const { ctrl, feeds, lists } = recordingController();
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, true);
		ctrl.fetchInbox('org-a', true);
		const signals = [...feeds, ...lists].map(({ signal }) => signal);
		expect(signals).toHaveLength(3);
		signals.forEach(expectLiveSignal);

		ctrl.dispose();
		expect(signals.map((signal) => signal?.aborted)).toEqual([true, true, true]);

		feeds[0].reply.resolve({ rows: [sampleRow('after-dispose')], more: 0 });
		feeds[1].reply.reject(cancelled());
		lists[0].reply.reject(cancelled());
		await settle();
		expect(ctrl.activityRows).toBeUndefined();
		expect([ctrl.feedPhase, ctrl.decisionPhase, ctrl.inboxPhase]).toEqual([
			'loading',
			'loading',
			'loading'
		]);
		expect(ctrl.decisionError).toBeUndefined();
	});

	it('aborts a superseded read; its kept refusals still revoke, its answer and failure do not land', async () => {
		const { ctrl, feeds, lists } = recordingController();
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		feeds[0].reply.resolve({ rows: [chatRow], more: 0, authorizedConversationIds: ['conv'] });
		await settle();
		// The grant schedules an Inbox reconcile; let it finish so the next reads are the test's.
		expect(lists).toHaveLength(1);
		lists[0].reply.resolve([openInboxItem, externalItem]);
		await settle();
		expect(ctrl.allowsConversation('conv')).toBe(true);
		expect(ctrl.directInboxItems).toEqual([openInboxItem, externalItem]);

		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		ctrl.fetchMainFeed('org-a', { kind: 'all', project: 'p-1' }, true);
		ctrl.fetchInbox('org-a', false);
		ctrl.fetchInbox('org-a', true);
		const [staleFeed, currentFeed] = feeds.slice(-2);
		const [staleList, currentList] = lists.slice(-2);
		expect(currentFeed.query).toEqual({ kind: 'all', project: 'p-1' });
		expect(staleFeed.signal?.aborted).toBe(true);
		expectLiveSignal(currentFeed.signal);
		expect(staleList.signal?.aborted).toBe(true);
		expectLiveSignal(currentList.signal);

		// Refusals the transport keeps after a cancel still revoke access (fail closed).
		staleFeed.onChatAccess?.({ denied: 'conv' });
		expect(ctrl.allowsConversation('conv')).toBe(false);
		staleFeed.reply.resolve({ rows: [sampleRow('stale')], more: 3, inventoryDenied: true });
		staleList.onMailbox?.({ references: [], denied: true });
		staleList.reply.reject(cancelled());
		await settle();
		// The aborted read's rows, errors and failures never land.
		expect(ctrl.activityRows).toBeUndefined();
		expect([ctrl.feedPhase, ctrl.feedError, ctrl.feedMore]).toEqual(['loading', undefined, 0]);
		expect(ctrl.inboxPhase).toBe('loading');
		expect(ctrl.activityCatchupFailedOrg).toBeUndefined();
		expect(ctrl.inboxCatchupFailedOrg).toBeUndefined();

		// Reads that started before the refusals cannot restore what they withdrew.
		currentFeed.reply.resolve({ rows: [chatRow], more: 0, authorizedConversationIds: ['conv'] });
		currentList.reply.resolve([openInboxItem, externalItem]);
		await settle();
		expect(ctrl.allowsConversation('conv')).toBe(false);
		expect(ctrl.activityRows).toEqual([]);
		expect(ctrl.directInboxItems).toEqual([externalItem]);
		expect([ctrl.feedPhase, ctrl.inboxPhase]).toEqual(['ready', 'ready']);
		expect(ctrl.activityCatchupFailedOrg).toBeUndefined();
		expect(ctrl.inboxCatchupFailedOrg).toBeUndefined();
	});

	it.each(['before', 'after'])(
		'shows only the newer Inbox read when a superseded read resolves %s it',
		async (order) => {
			const { ctrl, lists } = recordingController();
			const staleItem = { ...externalItem, id: 'stale:1', title: 'Superseded Inbox answer' };
			ctrl.fetchInbox('org-a', true);
			ctrl.fetchInbox('org-a', true);
			const [stale, current] = lists;
			expect(stale.signal?.aborted).toBe(true);
			expectLiveSignal(current.signal);

			if (order === 'before') {
				stale.reply.resolve([staleItem, openInboxItem]);
				await settle();
				expect(ctrl.directInboxItems).toBeUndefined();
				expect(ctrl.inboxPhase).toBe('loading');
			}
			current.reply.resolve([externalItem]);
			await settle();
			if (order === 'after') {
				stale.reply.resolve([staleItem, openInboxItem]);
				await settle();
			}
			expect(ctrl.directInboxItems).toEqual([externalItem]);
			expect(ctrl.inboxPhase).toBe('ready');
			expect(lists).toHaveLength(2);
		}
	);

	it('prunes on an Inbox refusal kept by a superseded feed read, without failing', async () => {
		const { ctrl, feeds, lists } = recordingController();
		const work = sampleRow('work');
		const openInboxRow: ActivityRow = { ...sampleRow('inbox:hq:review:r1'), fromOpenInbox: true };
		ctrl.fetchInbox('org-a', true);
		lists[0].reply.resolve([openInboxItem, externalItem]);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, true);
		feeds[0].reply.resolve({ rows: [openInboxRow, work], more: 0 });
		await settle();
		expect(ctrl.activityRows).toEqual([openInboxRow, work]);
		expect(ctrl.directInboxItems).toEqual([openInboxItem, externalItem]);

		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		const [superseded, current] = feeds.slice(-2);
		expect(superseded.signal?.aborted).toBe(true);
		expectLiveSignal(current.signal);

		superseded.onInboxDenied?.({ references: [], denied: true });
		superseded.reply.reject(cancelled());
		await settle();
		expect(ctrl.activityRows).toEqual([work]);
		expect(ctrl.directInboxItems).toEqual([externalItem]);
		expect([ctrl.feedPhase, ctrl.feedError, ctrl.inboxPhase]).toEqual([
			'ready',
			undefined,
			'ready'
		]);
		expect(ctrl.activityCatchupFailedOrg).toBeUndefined();
		expect(ctrl.inboxCatchupFailedOrg).toBeUndefined();
	});

	it('aborts reads on every scope reset; a kept Inbox refusal prunes but nothing fails', async () => {
		const { ctrl, feeds, lists } = recordingController();
		ctrl.fetchInbox('org-a', true);
		lists[0].reply.resolve([openInboxItem, externalItem]);
		await settle();

		ctrl.fetchInbox('org-a', false);
		ctrl.fetchMainFeed('org-a', { kind: 'all' }, false);
		ctrl.fetchDecisionFeed('org-a', { kind: 'decision' }, false);
		const signals = [lists[1].signal, feeds[0].signal, feeds[1].signal];
		signals.forEach(expectLiveSignal);
		lists[1].onMailbox?.({ references: [], denied: true });

		ctrl.resetInboxScope();
		ctrl.resetMainScope();
		ctrl.resetDecisionScope('org-a');
		expect(signals.map((signal) => signal?.aborted)).toEqual([true, true, true]);

		lists[1].reply.reject(cancelled());
		feeds[0].reply.reject(cancelled());
		feeds[1].reply.reject(cancelled());
		await settle();
		expect(ctrl.directInboxItems).toEqual([externalItem]);
		expect([ctrl.inboxPhase, ctrl.feedPhase, ctrl.decisionPhase]).toEqual([
			'ready',
			'loading',
			'loading'
		]);
		expect([ctrl.feedError, ctrl.decisionError]).toEqual([undefined, undefined]);
		expect(ctrl.inboxCatchupFailedOrg).toBeUndefined();
		expect(ctrl.activityCatchupFailedOrg).toBeUndefined();
		expect(ctrl.decisionCatchupFailedOrg).toBeUndefined();
	});

	it('applies a history refusal the real transport keeps after a filter change aborts the read', async () => {
		const snapshot = {
			position: { epoch: 1, seq: 1 },
			teams: [],
			members: [{ id: 'm-1', name: 'Alex Kim', kind: 'person', owner: true, version: 1 }],
			projects: [],
			areas: []
		} as unknown as OrgSnapshot;
		let refuseHistory = false;
		const refusalHeaders = Promise.withResolvers<void>();
		const send = createJsonHttp({
			origin: 'http://localhost:4173',
			timeoutMs: 5000,
			maxRequestBytes: 10_000,
			maxResponseBytes: 100_000,
			fetch: async (url) => {
				if (new URL(String(url)).pathname.endsWith('/chat/conversations')) {
					const conversations = [
						{ id: 'conv', kind: 'channel', members: ['m-1'], is_member: true }
					];
					return Response.json({ ok: true, result: { conversations } });
				}
				if (!refuseHistory) return Response.json({ ok: true, result: { messages: [] } });
				// The 403 headers arrive; the body is still streaming when the read is replaced.
				const body = new ReadableStream(
					{ pull: () => refusalHeaders.resolve() },
					{ highWaterMark: 0 }
				);
				return new Response(body, {
					status: 403,
					headers: { 'Content-Type': 'application/json' }
				});
			}
		});
		const json = createSessionJsonRequests((request) =>
			send({ ...request, proof: 'opaque-proof' })
		);
		let stallOrganizationView = false;
		const ctrl = new ActivityFeedController({
			activityApi: createHttpActivityApi({
				http: {
					read: (path, signal, options) => json.read(path, signal, options),
					submit: (path, body, signal, options) => json.submit(path, body, signal, options)
				},
				orgApi: {
					view: () =>
						stallOrganizationView
							? new Promise<never>(() => {})
							: Promise.resolve({ snapshot } as never)
				},
				workItemsApi: { queue: async () => ({ rows: [] }) as never },
				inboxApi: { list: async () => [] }
			}),
			inboxApi: { list: async () => [] },
			getOrganizationId: () => 'org-1',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});
		ctrl.fetchMainFeed('org-1', { kind: 'all' }, true);
		await vi.waitFor(() => expect(ctrl.allowsConversation('conv')).toBe(true));

		refuseHistory = true;
		ctrl.fetchMainFeed('org-1', { kind: 'all' }, false);
		await refusalHeaders.promise;
		// The replacement read stalls before it lists conversations, so only the kept refusal revokes.
		stallOrganizationView = true;
		ctrl.fetchMainFeed('org-1', { kind: 'all', project: 'p-1' }, true);
		await vi.waitFor(() => expect(ctrl.allowsConversation('conv')).toBe(false));
		expect([ctrl.feedPhase, ctrl.feedError]).toEqual(['loading', undefined]);
		expect(ctrl.activityCatchupFailedOrg).toBeUndefined();
		ctrl.dispose();
	});
});

describe('ActivityFeedController live starts', () => {
	const flush = async () => {
		for (let i = 0; i < 5; i++) await Promise.resolve();
	};

	it('takes live starts only from applied loads and reloads nothing when a subscription opens', async () => {
		const staleFeed = deferred<ActivityFeedResult>();
		const feed = vi
			.fn<(id: string) => Promise<ActivityFeedResult>>()
			.mockReturnValueOnce(staleFeed.promise)
			.mockResolvedValue({ rows: [], more: 0, positions: { org: { epoch: 1, seq: 8 } } });
		const list = vi.fn(
			async (
				_id: string,
				_signal?: AbortSignal,
				_open?: unknown,
				_snoozed?: unknown,
				onPositions?: (p: object) => void
			) => {
				onPositions?.({ org: { epoch: 1, seq: 6 } });
				return [];
			}
		);
		const ctrl = new ActivityFeedController({
			activityApi: { feed },
			inboxApi: { list },
			getOrganizationId: () => 'org-1',
			getActiveAllQuery: () => ({ kind: 'all' }),
			getActiveDecisionQuery: () => ({ kind: 'decision' }),
			isDecisionTabActive: () => false,
			refreshShell: async () => undefined
		});

		ctrl.fetchMainFeed('org-1', { kind: 'all' }, true);
		ctrl.fetchMainFeed('org-1', { kind: 'all' }, true);
		ctrl.fetchInbox('org-1', true);
		await flush();
		staleFeed.resolve({ rows: [], more: 0, positions: { org: { epoch: 1, seq: 1 } } });
		await flush();
		expect(ctrl.activityStart.current?.positions).toEqual({ org: { epoch: 1, seq: 8 } });
		expect(ctrl.inboxStart.current?.positions).toEqual({ org: { epoch: 1, seq: 6 } });

		ctrl.onInboxSubscribed('org-1');
		ctrl.onActivitySubscribed('org-1');
		await flush();
		expect(list).toHaveBeenCalledOnce();
		expect(feed).toHaveBeenCalledTimes(2);
	});
});
