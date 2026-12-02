import { decodeAttachmentMetaList, type AttachmentMeta } from '$lib/platform/http/attachments-meta';
import { asNum, asRec, asStr } from '$lib/platform/http/decode';
import { unwrapGatewayResult, type GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import { chatThreadRootId } from '$lib/proto-chat';
import { toAppError, type AppError } from '$lib/proto';
import type { ActivityChatAccess, ActivityScope, ActivityThreadTarget } from './types';

export interface WireConversation {
	id: string;
	kind: string;
	name?: string;
	members: string[];
	isMember?: boolean;
	lastMessageAt: string;
	hasMessages: boolean;
	projectId?: string;
	teamId?: string;
}

export interface WireMessage {
	attachments: AttachmentMeta[];
	id: string;
	conversationId: string;
	from: string;
	fromName?: string;
	fromKind?: 'agent' | 'person';
	kind: string;
	body?: string;
	at: string;
	threadRootId?: string;
	alsoInChannel: boolean;
	folded?: boolean;
}

function asIso(v: unknown): string {
	if (typeof v === 'string' && v) return v;
	if (typeof v === 'number' && Number.isFinite(v)) return new Date(v).toISOString();
	return new Date(0).toISOString();
}

function extractMemberIds(raw: unknown): string[] {
	if (!Array.isArray(raw)) return [];
	const out: string[] = [];
	for (const entry of raw) {
		if (typeof entry === 'string') {
			if (entry) out.push(entry);
			continue;
		}
		const rec = asRec(entry);
		const id = asStr(rec?.employee_id) ?? asStr(rec?.id);
		if (id && !asStr(rec?.left_at)) out.push(id);
	}
	return out;
}

function decodeConversation(raw: unknown): WireConversation | undefined {
	const r = asRec(raw);
	const id = asStr(r?.id);
	if (!r || !id) return undefined;
	const auto = asRec(r.auto);
	const projectId =
		asStr(r.project_id) ?? (auto?.type === 'project' ? asStr(auto.project_id) : undefined);
	const teamId = asStr(r.team_id) ?? (auto?.type === 'team' ? asStr(auto.team_id) : undefined);
	const members = Array.isArray(r.members)
		? extractMemberIds(r.members)
		: extractMemberIds(r.participants);
	return {
		id,
		kind: asStr(r.kind) ?? 'dm',
		name: asStr(r.name),
		members,
		lastMessageAt: asStr(r.last_message_at) ?? '',
		hasMessages: Boolean(asStr(r.last_message_id)),
		isMember: typeof r.is_member === 'boolean' ? r.is_member : undefined,
		...(projectId ? { projectId } : {}),
		...(teamId ? { teamId } : {})
	};
}

function decodeMessage(raw: unknown, fallbackConvId: string): WireMessage | undefined {
	const r = asRec(raw);
	const id = asStr(r?.id);
	if (!r || !id) return undefined;
	const senderRec = asRec(r.from) ?? asRec(r.sender);
	const senderKind = asStr(r.sender_kind);
	const from =
		senderKind === 'office' || senderKind === 'system'
			? 'office'
			: (asStr(r.sender_employee_id) ??
				asStr(r.from) ??
				asStr(r.sender_id) ??
				asStr(senderRec?.id) ??
				asStr(r.sender_display_name) ??
				'unknown');
	const fromName = asStr(r.sender_display_name) ?? asStr(senderRec?.name) ?? asStr(r.sender_name);
	const fromKind =
		senderRec?.kind === 'person' || senderKind === 'person'
			? 'person'
			: senderRec?.kind === 'agent' || senderKind === 'agent' || senderKind === 'employee'
				? 'agent'
				: undefined;
	return {
		id,
		conversationId: asStr(r.conversation_id) ?? fallbackConvId,
		from,
		...(fromName ? { fromName } : {}),
		...(fromKind ? { fromKind } : {}),
		kind: asStr(r.kind) ?? 'msg',
		body: asStr(r.body),
		at: asIso(r.created_at ?? r.at ?? r.timestamp_ms),
		attachments: decodeAttachmentMetaList(r.attachments),
		threadRootId: chatThreadRootId(r),
		alsoInChannel: r.also_in_channel === true,
		folded: Boolean(r.folded)
	};
}

export async function readChatFeed(
	http: GatewayHttpTransport,
	organizationId: string,
	selection: ActivityScope | (ActivityThreadTarget & { cursor?: number }),
	signal?: AbortSignal,
	onChatAccess?: (observation: ActivityChatAccess) => void
) {
	const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}/chat`;
	const thread = 'conversationId' in selection ? selection : undefined;
	// Both reads below report a 403/404 as access evidence, so it outlives a cancel.
	const convReply = await http.read(`${base}/conversations`, signal, {
		retainRefusalOnCancel: true
	});
	if (convReply.status === 403 || convReply.status === 404) {
		onChatAccess?.({ denied: thread?.conversationId });
		if (!thread) {
			return {
				inventoryDenied: true,
				conversations: [],
				messages: [],
				hasMessages: false,
				authorizedConversationIds: [],
				confirmedHistoryConversationIds: [],
				deniedConversationIds: [],
				nextCursor: undefined
			};
		}
	}
	signal?.throwIfAborted();
	const convResult = unwrapGatewayResult(convReply, 'Conversations could not be loaded.');
	const rawConvs: unknown = convResult.conversations;
	const conversations = Array.isArray(rawConvs) ? rawConvs.map(decodeConversation) : [];
	if (!Array.isArray(rawConvs) || conversations.some((conv) => conv === undefined)) {
		throw {
			source: 'api',
			code: 'unavailable',
			message: 'Conversations could not be loaded.'
		} satisfies AppError;
	}
	const authorized = conversations.filter((conv): conv is WireConversation => conv !== undefined);
	if (!thread) onChatAccess?.({ inventory: authorized.map(({ id }) => id) });

	// The office conversation list already applies its read policy, including owner reads.
	const selected =
		'conversationId' in selection
			? authorized.filter((conv) => conv.id === selection.conversationId)
			: authorized
					.filter(
						(conv) =>
							(!selection.project || conv.projectId === selection.project) &&
							(!selection.team || conv.teamId === selection.team)
					)
					.sort((a, b) => b.lastMessageAt.localeCompare(a.lastMessageAt))
					.slice(0, 20);
	const lists = await Promise.all(
		selected.map(async (conv) => {
			try {
				const body = {
					conversation: conv.id,
					limit: 30,
					...(thread ? { thread_id: thread.id } : { top_level_only: true }),
					...(thread?.cursor !== undefined ? { cursor: thread.cursor } : {})
				};
				const reply = await http.submit(`${base}/messages/list`, body, signal, {
					retainRefusalOnCancel: true
				});
				if (reply.status === 403 || reply.status === 404) {
					onChatAccess?.({ denied: conv.id });
					if (!thread) return { messages: [], denied: true };
				}
				signal?.throwIfAborted();
				const res = unwrapGatewayResult(reply, 'Messages could not be loaded.');
				const items = Array.isArray(res.messages) ? res.messages : undefined;
				const cursor = asNum(res.next_cursor);
				const nextCursor =
					thread &&
					cursor !== undefined &&
					Number.isSafeInteger(cursor) &&
					cursor > 0 &&
					(thread.cursor === undefined || cursor < thread.cursor)
						? cursor
						: undefined;
				const messages = (items ?? [])
					.map((item) => decodeMessage(item, conv.id))
					.filter((m): m is WireMessage => m?.conversationId === conv.id);
				const historyConfirmed =
					items !== undefined &&
					messages.length === items.length &&
					items.every((item) => {
						const conversationId = asRec(item)?.conversation_id;
						return conversationId === undefined || conversationId === conv.id;
					});
				return { messages, historyConfirmed, nextCursor };
			} catch (err) {
				if (signal?.aborted || thread) throw err;
				const { code } = toAppError(err);
				const denied = code === 'not_found' || code === 'not_authorized';
				if (denied) onChatAccess?.({ denied: conv.id });
				return { messages: [], denied };
			}
		})
	);

	const denied = new Set(selected.filter((_conv, i) => lists[i]?.denied).map(({ id }) => id));
	const visible = authorized.filter(({ id }) => !denied.has(id));
	return {
		conversations: selected.filter(({ id }) => !denied.has(id)),
		messages: lists.flatMap((page) => page.messages),
		hasMessages: visible.some((conversation) => conversation.hasMessages),
		authorizedConversationIds: visible.map(({ id }) => id),
		confirmedHistoryConversationIds: selected
			.filter((_conv, index) => lists[index]?.historyConfirmed)
			.map(({ id }) => id),
		deniedConversationIds: [...denied],
		nextCursor: lists[0]?.nextCursor
	};
}
