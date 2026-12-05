import { isRawUuid, resolveActorDisplayName } from '$lib/format';
import type { AppError, OrgSnapshot } from '$lib/proto';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import { earliestPositions, type FeedPositions } from '$lib/platform/http/event-cursor';
import type { InboxApi } from '$lib/modules/inbox/api';
import type { InboxItem, OpenMailboxCoverage, SnoozedChatCoverage } from '$lib/modules/inbox';
import type { OrgApi } from '$lib/modules/organization/api';
import type { WorkItemsApi } from '$lib/modules/workitems/api';
import { STATUS_WORD, TYPE_WORD, taskHref } from '$lib/modules/workitems/present';
import type { TaskRow } from '$lib/modules/workitems/types';
import type { ActivityApi } from './api';
import { matchesQuery } from './filter';
import { chatRowId, inboxConversationId, openMailboxRecord } from './conversation-identity';
import { readChatFeed, type WireConversation, type WireMessage } from './http-chat';
import { createSameTaskReads } from './same-task-reads';
import type {
	ActivityAction,
	ActivityActor,
	ActivityChatAccess,
	ActivityOptions,
	ActivityPage,
	ActivityQuery,
	ActivityRow,
	ActivityScope,
	ActivityThread,
	ActivityThreadTarget
} from './types';

export interface HttpActivityApiDeps {
	http: GatewayHttpTransport;
	orgApi: Pick<OrgApi, 'view'>;
	workItemsApi: Pick<WorkItemsApi, 'queue'>;
	inboxApi: Pick<InboxApi, 'list'>;
	viewerId?: (organizationId: string) => string | undefined;
	sessionGeneration?: () => number;
	subscribe?: (
		organizationId: string,
		positions: FeedPositions | undefined,
		onEvent: (invalidatesChat?: boolean) => void
	) => () => void;
}

function actorMap(snapshot: OrgSnapshot): Map<string, ActivityActor> {
	const map = new Map<string, ActivityActor>();
	for (const m of snapshot.members) {
		map.set(m.id, {
			id: m.id,
			name: m.name,
			kind: m.kind === 'person' ? 'person' : 'agent'
		});
	}
	return map;
}

function resolveActor(
	map: Map<string, ActivityActor>,
	id: string,
	fallback?: ActivityActor
): ActivityActor {
	const known = map.get(id);
	if (known && !isRawUuid(known.name)) return known;
	const resolvedName = id === 'local-owner' ? 'You' : undefined;
	const name = resolveActorDisplayName(fallback?.name, id, resolvedName);
	return {
		id,
		name,
		kind: known?.kind ?? (id === 'local-owner' ? 'person' : (fallback?.kind ?? 'agent'))
	};
}

function taskVerb(row: TaskRow): { action: ActivityAction; verb: string } {
	if (row.status === 'done') return { action: 'task-done', verb: 'completed' };
	if (row.status === 'blocked') return { action: 'task', verb: 'marked blocked' };
	if (row.status === 'in_progress') return { action: 'task', verb: 'is working on' };
	if (row.type === 'bug') return { action: 'bug', verb: 'reported' };
	return { action: 'task', verb: 'updated' };
}

function seedPeople(
	base: Map<string, ActivityActor>,
	conversations: readonly WireConversation[],
	messages: readonly WireMessage[]
): Map<string, ActivityActor> {
	const seeded = new Map(base);
	const record = (id: string, rawName: string | undefined) => {
		const trimmed = rawName?.trim();
		if (!trimmed || isRawUuid(trimmed) || trimmed === id) return;
		const existing = seeded.get(id);
		if (existing && !isRawUuid(existing.name) && existing.name !== id) return;
		seeded.set(id, { id, name: trimmed, kind: existing?.kind ?? 'agent' });
	};
	for (const conv of conversations) {
		if (!conv.memberNames) continue;
		for (const [id, name] of Object.entries(conv.memberNames)) record(id, name);
	}
	for (const msg of messages) record(msg.from, msg.fromName);
	return seeded;
}

function buildWorkRows(
	rows: readonly TaskRow[],
	people: Map<string, ActivityActor>
): ActivityRow[] {
	return rows.map((row) => {
		const rawActor = row.assignee ?? row.reporter;
		const actor = resolveActor(people, rawActor.id, {
			id: rawActor.id,
			name: rawActor.name,
			kind: rawActor.kind
		});
		const { action, verb } = taskVerb(row);
		const teamIds = [row.team.id, ...(row.assignedTeam ? [row.assignedTeam.id] : [])];
		const memberIds = [row.reporter.id, ...(row.assignee ? [row.assignee.id] : [])];
		return {
			id: `work:${row.id}:${row.revision}`,
			at: row.updatedAt || row.statusAt || row.createdAt,
			actor,
			kind: 'work',
			action,
			text: `${verb} ${TYPE_WORD[row.type]} ${row.ref} · ${row.title}`,
			preview:
				row.status === 'blocked' && row.blockedReason
					? `Blocked: ${row.blockedReason}`
					: STATUS_WORD[row.status],
			href: { path: taskHref(row.ref), label: row.ref },
			teamIds,
			projectIds: row.project ? [row.project.id] : [],
			memberIds
		};
	});
}

function buildInboxRows(
	items: readonly InboxItem[],
	people: Map<string, ActivityActor>
): ActivityRow[] {
	return items.map((item) => {
		const conversationId = inboxConversationId(item);
		const openMailbox = openMailboxRecord(item);
		const snoozedChatMessageId = item.snoozedChatMessageId;
		const isDecision = item.kind === 'decision';
		const actor = resolveActor(people, item.who.id, {
			id: item.who.id,
			name: item.who.name,
			kind: item.who.kind
		});
		return {
			id: `inbox:${item.id}`,
			...(conversationId ? { conversationId } : {}),
			...(item.fromOpenInbox ? { fromOpenInbox: true } : {}),
			...(openMailbox ? { openMailbox } : {}),
			...(snoozedChatMessageId ? { snoozedChatMessageId } : {}),
			at: item.handled?.at ?? item.created_at,
			actor,
			kind: isDecision ? 'decision' : 'conversation',
			action: isDecision ? 'decision' : 'message',
			text: item.handled?.outcome ? `${item.title} · ${item.handled.outcome}` : item.title,
			preview: item.why || undefined,
			...(item.attachments?.length ? { attachments: item.attachments } : {}),
			href: item.open ?? { path: `/inbox?item=${encodeURIComponent(item.id)}`, label: 'Inbox' },
			teamIds: item.team ? [item.team.id] : [],
			projectIds: item.project ? [item.project.id] : [],
			memberIds: [actor.id]
		};
	});
}

function conversationTitle(conv: WireConversation, people: Map<string, ActivityActor>): string {
	if (conv.kind === 'channel') return `#${conv.name ?? conv.id}`;
	const names = conv.members.map((id) => resolveActor(people, id).name);
	return names.join(', ') || 'Direct message';
}

function buildChatRows(
	conversations: readonly WireConversation[],
	messages: readonly WireMessage[],
	people: Map<string, ActivityActor>
): ActivityRow[] {
	const convById = new Map(conversations.map((c) => [c.id, c]));
	const byMessage = new Map<string, WireMessage>();
	for (const msg of messages) {
		if (msg.threadRootId && !msg.alsoInChannel) continue;
		byMessage.set(msg.id, msg);
	}
	const recent = [...byMessage.values()].sort((a, b) => b.at.localeCompare(a.at)).slice(0, 80);

	return recent.map((msg) => {
		const conv = convById.get(msg.conversationId);
		const title = conv ? conversationTitle(conv, people) : 'Conversation';
		const actor = resolveActor(
			people,
			msg.from,
			msg.fromName ? { id: msg.from, name: msg.fromName, kind: 'agent' } : undefined
		);
		const action: ActivityAction = msg.kind === 'announcement' ? 'broadcast' : 'message';
		const threadId = msg.threadRootId ?? msg.id;
		const chatLocation = new URLSearchParams({
			c: msg.conversationId,
			m: msg.id,
			thread: threadId
		});
		return {
			id: chatRowId(msg.id),
			at: msg.at,
			actor,
			kind: 'conversation',
			action,
			text:
				msg.kind === 'announcement' ? `posted an update in ${title}` : `sent a message in ${title}`,
			preview: msg.body?.trim().slice(0, 180) || undefined,
			...(msg.attachments.length ? { attachments: msg.attachments } : {}),
			href: {
				path: `/chat?${chatLocation}`,
				label: title
			},
			teamIds: conv?.teamId ? [conv.teamId] : [],
			projectIds: conv?.projectId ? [conv.projectId] : [],
			memberIds: conv?.members ?? [msg.from],
			thread: { id: threadId, conversationId: msg.conversationId, with: title }
		};
	});
}

export function createHttpActivityApi(deps: HttpActivityApiDeps): ActivityApi {
	const threadListeners = new Set<(organizationId: string) => void>();

	function ensureCurrent(generation: number | undefined, signal?: AbortSignal): void {
		signal?.throwIfAborted();
		if (generation !== deps.sessionGeneration?.()) {
			throw {
				source: 'api',
				code: 'unavailable',
				message: 'The Activity session changed.'
			} satisfies AppError;
		}
	}

	async function collectRows(
		organizationId: string,
		scope: ActivityScope,
		signal?: AbortSignal,
		onOpenMailboxDenied?: (coverage: OpenMailboxCoverage) => void,
		onChatAccess?: (observation: ActivityChatAccess) => void
	) {
		const generation = deps.sessionGeneration?.();
		const { snapshot } = await deps.orgApi.view(organizationId, signal);
		ensureCurrent(generation, signal);
		let openMailbox: OpenMailboxCoverage | undefined;
		let snoozedChat: SnoozedChatCoverage | undefined;
		let inboxPositions: FeedPositions = {};
		const [workRes, inboxRes, chatRes] = await Promise.allSettled([
			deps.workItemsApi.queue(organizationId, { kind: 'organization' }, signal),
			deps.inboxApi.list(
				organizationId,
				signal,
				(coverage) => {
					// A refusal the transport kept after a cancel still counts, but never across sessions.
					if (coverage?.denied && generation !== deps.sessionGeneration?.()) return;
					if (coverage?.denied && onOpenMailboxDenied) onOpenMailboxDenied(coverage);
					else openMailbox = coverage;
				},
				(coverage) => (snoozedChat = coverage),
				(positions) => (inboxPositions = positions)
			),
			readChatFeed(deps.http, organizationId, scope, signal, (observation) => {
				if (generation === deps.sessionGeneration?.()) onChatAccess?.(observation);
			})
		]);
		ensureCurrent(generation, signal);

		const chat = chatRes.status === 'fulfilled' ? chatRes.value : undefined;
		const inventoryDenied = chat?.inventoryDenied;
		const people = chat
			? seedPeople(actorMap(snapshot), chat.conversations, chat.messages)
			: actorMap(snapshot);
		const rows: ActivityRow[] = [];
		if (workRes.status === 'fulfilled') rows.push(...buildWorkRows(workRes.value.rows, people));
		if (inboxRes.status === 'fulfilled') {
			const items = inventoryDenied
				? inboxRes.value.filter((item) => !inboxConversationId(item))
				: inboxRes.value;
			rows.push(...buildInboxRows(items, people));
		}
		const messaging: ActivityPage['sources']['messaging'] =
			chat && !inventoryDenied ? 'connected' : 'not-connected';
		if (chat) rows.push(...buildChatRows(chat.conversations, chat.messages, people));

		rows.sort((a, b) => b.at.localeCompare(a.at));
		// The org view was read before the rest, so its position bounds them all; messaging is bounded by what is shown.
		const inboxShown = inboxRes.status === 'fulfilled' ? inboxPositions : undefined;
		const chatShown = chat && !inventoryDenied ? (chat.positions ?? {}) : undefined;
		const { messaging: messagingStart } =
			inboxShown && chatShown
				? earliestPositions(inboxShown, chatShown)
				: (inboxShown ?? chatShown ?? {});
		const { position: org } = snapshot;
		return {
			positions: { ...(org && { org }), ...(messagingStart && { messaging: messagingStart }) },
			rows,
			messaging,
			openMailbox: inboxRes.status === 'fulfilled' || openMailbox?.denied ? openMailbox : undefined,
			snoozedChat: inboxRes.status === 'fulfilled' ? snoozedChat : undefined,
			authorizedConversationIds: inventoryDenied ? undefined : chat?.authorizedConversationIds,
			confirmedHistoryConversationIds: chat?.confirmedHistoryConversationIds,
			inventoryDenied,
			deniedConversationIds: chat?.deniedConversationIds,
			organizationEmpty: rows.length === 0 && !chat?.hasMessages
		};
	}

	// A live event refreshes the main and Decisions feeds in one task; they share one collection.
	const feedReads = createSameTaskReads<
		Awaited<ReturnType<typeof collectRows>>,
		{
			signal?: AbortSignal;
			onOpenMailboxDenied?: (coverage: OpenMailboxCoverage) => void;
			onChatAccess?: (observation: ActivityChatAccess) => void;
		}
	>();

	return Object.freeze<ActivityApi>({
		async feed(
			organizationId: string,
			query: ActivityQuery,
			limit: number,
			signal?: AbortSignal,
			onOpenMailboxDenied?: (coverage: OpenMailboxCoverage) => void,
			onChatAccess?: (observation: ActivityChatAccess) => void
		): Promise<ActivityPage> {
			const {
				rows,
				messaging,
				organizationEmpty,
				authorizedConversationIds,
				confirmedHistoryConversationIds,
				inventoryDenied,
				deniedConversationIds,
				openMailbox,
				snoozedChat,
				positions
			} = await feedReads(
				JSON.stringify([
					organizationId,
					query.team,
					query.member,
					query.project,
					!onOpenMailboxDenied,
					!onChatAccess
				]),
				{ signal, onOpenMailboxDenied, onChatAccess },
				(shared, callers) =>
					collectRows(
						organizationId,
						query,
						shared,
						onOpenMailboxDenied &&
							((coverage) => callers.forEach((caller) => caller.onOpenMailboxDenied?.(coverage))),
						onChatAccess &&
							((observation) => callers.forEach((caller) => caller.onChatAccess?.(observation)))
					)
			);
			const matching = rows.filter((row) => matchesQuery(row, query));
			return {
				rows: matching.slice(0, limit),
				more: Math.max(0, matching.length - limit),
				organizationEmpty,
				sources: { messaging, git: 'ok' },
				authorizedConversationIds,
				confirmedHistoryConversationIds,
				inventoryDenied,
				deniedConversationIds,
				openMailbox,
				snoozedChat,
				positions
			};
		},

		async options(organizationId: string): Promise<ActivityOptions> {
			const { snapshot } = await deps.orgApi.view(organizationId);
			return {
				teams: [...snapshot.teams]
					.map((t) => ({ id: t.id, name: t.name }))
					.sort((a, b) => a.name.localeCompare(b.name)),
				members: [...snapshot.members]
					.map((m) => ({ id: m.id, name: m.name }))
					.sort((a, b) => a.name.localeCompare(b.name)),
				projects: [...(snapshot.projects ?? [])]
					.filter((p) => !p.archived)
					.map((p) => ({ id: p.id, name: p.name }))
					.sort((a, b) => a.name.localeCompare(b.name))
			};
		},

		async thread(
			organizationId: string,
			target: ActivityThreadTarget,
			signal?: AbortSignal,
			cursor?: number,
			onConversationDenied?: () => void
		): Promise<ActivityThread> {
			const generation = deps.sessionGeneration?.();
			const ensureThreadCurrent = () => ensureCurrent(generation, signal);
			const deny = () => {
				if (generation === deps.sessionGeneration?.()) onConversationDenied?.();
			};
			const read = async () => {
				const { snapshot } = await deps.orgApi.view(organizationId, signal);
				ensureThreadCurrent();
				const chat = await readChatFeed(
					deps.http,
					organizationId,
					{ ...target, cursor },
					signal,
					(observation) => {
						if ('denied' in observation) deny();
					}
				);
				return { snapshot, chat };
			};
			const { snapshot, chat } = await read().catch((error) => {
				ensureThreadCurrent();
				throw error;
			});
			ensureThreadCurrent();
			const conv = chat.conversations[0];
			if (!conv) {
				deny();
				throw {
					source: 'api',
					code: 'not_found',
					message: 'That conversation is no longer available.'
				} satisfies AppError;
			}
			const people = seedPeople(actorMap(snapshot), [conv], chat.messages);
			const viewer = deps.viewerId?.(organizationId);
			const otherId = conv.members.find((id) => id !== viewer) ?? conv.members[0] ?? 'unknown';
			const messages = chat.messages
				.filter(
					(m) =>
						m.conversationId === target.conversationId &&
						(m.id === target.id || m.threadRootId === target.id)
				)
				.sort((a, b) => a.at.localeCompare(b.at))
				.map((m) => ({
					id: m.id,
					at: m.at,
					from: resolveActor(
						people,
						m.from,
						m.fromName ? { id: m.from, name: m.fromName, kind: 'agent' } : undefined
					),
					body: m.body,
					...(m.attachments.length ? { attachments: m.attachments } : {})
				}));
			return {
				id: target.id,
				counterpart: resolveActor(people, otherId),
				ownerMayReply: conv.isMember ?? Boolean(viewer && conv.members.includes(viewer)),
				messages: [...new Map(messages.map((message) => [message.id, message])).values()],
				...(chat.nextCursor !== undefined ? { nextCursor: chat.nextCursor } : {})
			};
		},

		onThreadInvalidated(organizationId, onInvalidated) {
			const listener = (changedOrg: string) => {
				if (changedOrg === organizationId) onInvalidated();
			};
			threadListeners.add(listener);
			return () => {
				threadListeners.delete(listener);
			};
		},

		async subscribe(organizationId, positions, onChange, signal): Promise<() => void> {
			if (!deps.subscribe || signal?.aborted) return () => {};
			let stopped = false;
			const stop = deps.subscribe(organizationId, positions, (invalidatesChat) => {
				if (stopped || signal?.aborted) return;
				if (invalidatesChat) for (const listener of threadListeners) listener(organizationId);
				onChange();
			});
			return () => {
				stopped = true;
				stop();
			};
		}
	});
}
