import { decodeAttachmentMetaList, type AttachmentMeta } from '$lib/platform/http/attachments-meta';
import { asNum, asRec, asStr } from '$lib/platform/http/decode';
import { readFeedPositions } from '$lib/platform/http/event-cursor';
import {
	isRefusalStatus,
	unwrapGatewayResult,
	type GatewayHttpTransport
} from '$lib/platform/http/gateway-errors';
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
	kind: string;
	body?: string;
	at: string;
	threadRootId?: string;
	alsoInChannel: boolean;
}

function extractMemberIds(raw: unknown): string[] {
	if (!Array.isArray(raw)) return [];
	const out: string[] = [];
	for (const entry of raw) {
		const rec = asRec(entry);
		const id = asStr(rec?.employee_id);
		if (id && !asStr(rec?.left_at)) out.push(id);
	}
	return out;
}

function decodeConversation(raw: unknown): WireConversation | undefined {
	const r = asRec(raw);
	const id = asStr(r?.id);
	if (!r || !id) return undefined;
	const projectId = asStr(r.project_id);
	const teamId = asStr(r.team_id);
	return {
		id,
		kind: asStr(r.kind) ?? 'dm',
		name: asStr(r.name),
		members: extractMemberIds(r.members),
		lastMessageAt: asStr(r.last_message_at) ?? '',
		hasMessages: Boolean(asStr(r.last_message_id)),
		isMember: typeof r.is_member === 'boolean' ? r.is_member : undefined,
		...(projectId ? { projectId } : {}),
		...(teamId ? { teamId } : {})
	};
}

/** Decodes an Office `ChatMessageView`; a row without its string `conversation_id` is malformed. */
function decodeMessage(raw: unknown): WireMessage | undefined {
	const r = asRec(raw);
	const id = asStr(r?.id);
	const conversationId = asStr(r?.conversation_id);
	if (!r || !id || !conversationId) return undefined;
	const from = r.sender_kind === 'office' ? 'office' : (asStr(r.sender_employee_id) ?? 'unknown');
	const fromName = asStr(r.sender_display_name);
	return {
		id,
		conversationId,
		from,
		...(fromName ? { fromName } : {}),
		kind: asStr(r.kind) ?? 'msg',
		body: asStr(r.body),
		at: asStr(r.created_at) || new Date(0).toISOString(),
		attachments: decodeAttachmentMetaList(r.attachments),
		threadRootId: chatThreadRootId(r),
		alsoInChannel: r.also_in_channel === true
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
	if (isRefusalStatus(convReply.status)) {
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
				nextCursor: undefined,
				positions: undefined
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
				if (isRefusalStatus(reply.status)) {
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
				// A malformed row or one filed under another conversation is dropped and leaves
				// this conversation's history unconfirmed.
				const messages = (items ?? [])
					.map((item) => decodeMessage(item))
					.filter((m): m is WireMessage => m?.conversationId === conv.id);
				const historyConfirmed = items !== undefined && messages.length === items.length;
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
		nextCursor: lists[0]?.nextCursor,
		positions: readFeedPositions(convResult)
	};
}
