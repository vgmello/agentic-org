import { asNum, asRec, asStr, type Rec } from '$lib/platform/http/decode';
import type { GatewayHttpTransport, GatewayReply } from '$lib/platform/http/gateway-errors';
import { isRawUuid, resolveActorDisplayName } from '$lib/format';
import { decodeAttachmentMetaList } from '$lib/platform/http/attachments-meta';
import { decodeDeliveredBecause } from '$lib/platform/http/delivery-reason';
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

interface SnoozedPage {
	items: unknown[];
	messageIds: string[];
	nextCursor?: number;
	snapshot?: string;
	valid: boolean;
}

async function fetchSnoozedPage(
	deps: SnoozedAppendDeps,
	path: string,
	cursor: number | undefined,
	signal?: AbortSignal
): Promise<SnoozedPage | undefined> {
	const body = { state: 'snoozed', limit: PAGE_LIMIT, ...(cursor !== undefined ? { cursor } : {}) };
	const reply = await (signal
		? deps.http.submit(path, body, signal)
		: deps.http.submit(path, body));
	if (!reply || reply.status === 404 || reply.status === 501) return undefined;
	const result = deps.unwrapInboxReply(reply, 'Snoozed items could not be loaded.');
	const items = Array.isArray(result.items) ? result.items : [];
	const ids = new Set<string>();
	for (const item of items) {
		const id = snoozedMessageId(asRec(item));
		if (id) ids.add(id);
	}
	const offset = cursor ?? 0;
	const next = asNum(result.next_cursor);
	const nextCursor =
		next !== undefined && Number.isSafeInteger(next) && next > offset ? next : undefined;
	const snapshot = asStr(result.snoozed_snapshot);
	return {
		items,
		messageIds: [...ids],
		nextCursor,
		snapshot: snapshot && /^[a-f0-9]{64}$/.test(snapshot) ? snapshot : undefined,
		valid:
			Array.isArray(result.items) &&
			items.length <= PAGE_LIMIT &&
			(cursor === undefined || items.length > 0) &&
			items.length === ids.size &&
			(result.next_cursor === undefined ||
				(items.length === PAGE_LIMIT && result.next_cursor === offset + items.length)) &&
			(result.degraded === undefined ||
				(Array.isArray(result.degraded) && result.degraded.length === 0))
	};
}

function mapSnoozedChatInboxItem(
	r: Rec,
	id: string,
	fallbackIso: string,
	existing?: InboxItem
): { item: InboxItem; rawSource?: string } {
	const rawKind = asStr(r.kind) ?? 'msg';
	const deliveredBecause =
		decodeDeliveredBecause(r.delivered_because) ?? existing?.delivered_because;
	const kind: InboxKind = existing?.kind ?? 'question';
	const fromId = asStr(r.from_member_id) ?? 'unknown';
	const rawDisplayName = asStr(r.from_display_name)?.trim();
	const validWireName =
		rawDisplayName && !isRawUuid(rawDisplayName) && rawDisplayName !== fromId
			? rawDisplayName
			: undefined;
	const existingWho = existing?.who;
	const existingName = existingWho?.name?.trim();
	const existingNameValid =
		!!existingName && !isRawUuid(existingName) && existingName !== existingWho?.id;
	const who = existingNameValid
		? existingWho!
		: validWireName
			? { id: existingWho?.id ?? fromId, name: validWireName, kind: existingWho?.kind ?? 'agent' }
			: (existingWho ?? { id: fromId, name: fromId, kind: 'agent' });
	const fallbackTitleFrom = resolveActorDisplayName(
		validWireName ?? existingWho?.name,
		who.id,
		undefined
	);
	const subject = asStr(r.subject)?.trim();
	const reason = asStr(r.reason)?.trim();
	const attachments = decodeAttachmentMetaList(r.attachments);
	const title = subject || existing?.title || reason || `Snoozed message from ${fallbackTitleFrom}`;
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
			...(existing?.fromOpenInbox ? { fromOpenInbox: true } : {}),
			snoozedChatMessageId: id,
			kind,
			source:
				deliveredBecause === 'announcement' || rawKind === 'announcement'
					? 'Chat announcement'
					: (existing?.source ?? (rawKind === 'request' ? 'Chat ask' : 'Chat message')),
			...(deliveredBecause ? { delivered_because: deliveredBecause } : {}),
			title,
			who,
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
	let snapshot: string | undefined;
	let consistent = true;
	try {
		for (let page = 0; page < 20; page += 1) {
			const res = await fetchSnoozedPage(deps, path, cursor, signal);
			if (!res) break;
			if (cursor === undefined) snapshot = res.snapshot;
			// A delegated or legacy reply supplies no proof, even for one page.
			consistent &&=
				snapshot !== undefined &&
				res.snapshot === snapshot &&
				res.valid &&
				res.messageIds.every((id) => !observed.has(id));
			for (const id of res.messageIds) observed.add(id);
			mergeSnoozedEntries(res.items, asOf, prevByMsgId, seenMsgIds, mapped);
			if (res.nextCursor === undefined) {
				complete = consistent;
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
