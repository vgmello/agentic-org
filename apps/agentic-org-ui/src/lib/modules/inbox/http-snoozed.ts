import { asNum, asRec, asStr, type Rec } from '$lib/platform/http/decode';
import type { GatewayHttpTransport, GatewayReply } from '$lib/platform/http/gateway-errors';
import { decodeAttachmentMetaList } from '$lib/platform/http/attachments-meta';
import type { InboxItem, InboxKind, SnoozedChatCoverage } from './types';

const PAGE_LIMIT = 100;

export interface SnoozedAppendDeps {
	http: Pick<GatewayHttpTransport, 'submit'>;
	unwrapInboxReply: (reply: GatewayReply, fallbackMessage: string) => Rec;
	extractMessageId: (reference: string) => string | undefined;
}

function snoozedCatchMessage(err: unknown, signal?: AbortSignal): string | undefined {
	if (signal?.aborted) throw err;
	const appErr = asRec(err);
	const code = asStr(appErr?.code);
	return code !== 'unsupported' && code !== 'not_found'
		? asStr(appErr?.message) || 'Could not load snoozed items. Try again.'
		: undefined;
}

function snoozedMessageId(record: Rec | undefined): string | undefined {
	const id = asStr(record?.id);
	return record?.state === 'snoozed' && id && id.trim() === id ? id : undefined;
}

function pageCoverage(result: Rec, cursor: number | undefined): SnoozedChatCoverage {
	const items = Array.isArray(result.items) ? result.items : [];
	const ids = new Set<string>();
	for (const item of items) {
		const id = snoozedMessageId(asRec(item));
		if (id) ids.add(id);
	}
	// Mutable offsets and degraded or malformed pages can prove presence only.
	const complete =
		cursor === undefined &&
		result.next_cursor === undefined &&
		Array.isArray(result.items) &&
		items.length <= PAGE_LIMIT &&
		ids.size === items.length &&
		(result.degraded === undefined ||
			(Array.isArray(result.degraded) && result.degraded.length === 0));
	return { messageIds: [...ids], complete };
}

async function fetchSnoozedPage(
	deps: SnoozedAppendDeps,
	path: string,
	cursor: number | undefined,
	signal?: AbortSignal
): Promise<{ items: unknown[]; nextCursor?: number; coverage: SnoozedChatCoverage } | undefined> {
	const body = { state: 'snoozed', limit: PAGE_LIMIT, ...(cursor !== undefined ? { cursor } : {}) };
	const reply = await (signal
		? deps.http.submit(path, body, signal)
		: deps.http.submit(path, body));
	if (!reply || reply.status === 404 || reply.status === 501) return undefined;
	const res = deps.unwrapInboxReply(reply, 'Snoozed items could not be loaded.');
	const next = asNum(res.next_cursor);
	return {
		items: Array.isArray(res.items) ? res.items : [],
		nextCursor:
			next !== undefined && Number.isSafeInteger(next) && next > (cursor ?? 0) ? next : undefined,
		coverage: pageCoverage(res, cursor)
	};
}

function mapSnoozedChatInboxItem(
	r: Rec,
	id: string,
	fallbackIso: string,
	existing?: InboxItem
): { item: InboxItem; rawSource?: string } {
	const rawKind = asStr(r.kind) ?? 'msg';
	const kind: InboxKind = existing?.kind ?? 'question';
	const fromId = asStr(r.from_member_id) ?? 'unknown';
	const fromName = asStr(r.from_display_name) ?? fromId;
	const subject = asStr(r.subject)?.trim();
	const reason = asStr(r.reason)?.trim();
	const attachments = decodeAttachmentMetaList(r.attachments);
	const title = subject || existing?.title || reason || `Snoozed message from ${fromName}`;
	const reference = existing?.id ?? `chat:msg:${id}`;
	const expiresAt = asStr(r.expires_at) ?? existing?.expires_at;
	const conversationId = asStr(r.conversation_id)?.trim();
	const threadId = asStr(r.thread_id)?.trim();
	const anchor = `m=${encodeURIComponent(id)}`;
	const chatPath = conversationId
		? `/chat?c=${encodeURIComponent(conversationId)}&${anchor}${
				threadId ? `&thread=${encodeURIComponent(threadId)}` : ''
			}`
		: `/chat?${anchor}`;
	const open =
		conversationId && (threadId || !existing?.open || !/[?&]c=/.test(existing.open.path))
			? { path: chatPath, label: existing?.open?.label ?? 'Open in Chat' }
			: (existing?.open ?? { path: chatPath, label: 'Open in Chat' });
	const recordedCreatedAt =
		asStr(r.created_at) ??
		(existing && !existing.created_at_inferred ? existing.created_at : undefined);
	return {
		rawSource: rawKind === 'request' ? 'ask' : 'mailbox',
		item: {
			id: reference,
			snoozedChatMessageId: id,
			kind,
			source: existing?.source ?? (rawKind === 'request' ? 'Chat ask' : 'Chat message'),
			title,
			who: existing?.who ?? { id: fromId, name: fromName, kind: 'agent' },
			team: existing?.team,
			project: existing?.project,
			why: reason ?? existing?.why ?? subject ?? 'Snoozed chat message waiting to return.',
			...(attachments.length ? { attachments } : {}),
			recommendation: existing?.recommendation,
			created_at: recordedCreatedAt ?? fallbackIso,
			...(recordedCreatedAt ? {} : { created_at_inferred: true }),
			expires_at: expiresAt,
			actions: existing?.actions.length ? existing.actions : ['reply', 'dismiss'],
			open,
			snoozeable: true,
			state: 'snoozed',
			snoozed_until: asStr(r.snoozed_until),
			snooze_note: asStr(r.snooze_note) || undefined
		}
	};
}

function mergeSnoozedEntries(
	rawEntries: unknown[],
	asOf: string,
	prevByMsgId: Map<string, InboxItem>,
	seenMsgIds: Set<string>,
	mapped: { item: InboxItem; rawSource?: string }[]
): void {
	for (const entry of rawEntries) {
		const raw = asRec(entry);
		const id = snoozedMessageId(raw);
		if (!raw || !id || seenMsgIds.has(id)) continue;
		seenMsgIds.add(id);
		mapped.push(mapSnoozedChatInboxItem(raw, id, asOf, prevByMsgId.get(id)));
	}
}

export async function appendSnoozedChatItems(
	deps: SnoozedAppendDeps,
	organizationId: string,
	asOf: string,
	prevEntries: Iterable<{ item: InboxItem }>,
	mapped: { item: InboxItem; rawSource?: string }[],
	signal?: AbortSignal
): Promise<{ coverage?: SnoozedChatCoverage; error?: string }> {
	const prevByMsgId = new Map<string, InboxItem>();
	for (const entry of prevEntries) {
		const mid = deps.extractMessageId(entry.item.id);
		if (mid) prevByMsgId.set(mid, entry.item);
	}
	const seenMsgIds = new Set(
		mapped.map((m) => deps.extractMessageId(m.item.id)).filter((id): id is string => Boolean(id))
	);
	const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/chat/inbox`;
	const observed = new Set<string>();
	let complete = false;
	let error: string | undefined;
	let cursor: number | undefined;
	try {
		for (let page = 0; page < 20; page += 1) {
			const res = await fetchSnoozedPage(deps, path, cursor, signal);
			if (!res) break;
			for (const id of res.coverage.messageIds) observed.add(id);
			mergeSnoozedEntries(res.items, asOf, prevByMsgId, seenMsgIds, mapped);
			if (res.nextCursor === undefined) {
				complete = res.coverage.complete;
				break;
			}
			if (page === 19) error = 'Showing the first 2,000 snoozed items; more exist on the server.';
			cursor = res.nextCursor;
		}
	} catch (err) {
		error = snoozedCatchMessage(err, signal);
	}
	const coverage =
		complete || observed.size > 0 ? { messageIds: [...observed], complete } : undefined;
	return { coverage, error };
}
