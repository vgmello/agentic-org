import type { AttachmentMeta } from '$lib/platform/http/attachments-meta';
import { asNum } from '$lib/platform/http/decode';
import { readFeedPositions } from '$lib/platform/http/event-cursor';
import {
	isRefusalStatus,
	unwrapGatewayResult,
	type GatewayHttpTransport
} from '$lib/platform/http/gateway-errors';
import {
	decodeChatConversation,
	decodeChatMessage,
	type DecodedChatConversation,
	type DecodedChatMessage
} from '$lib/modules/messaging';
import { toAppError, type AppError } from '$lib/proto';
import type { ActivityChatAccess, ActivityScope, ActivityThreadTarget } from './types';

export interface WireConversation {
	id: string;
	kind: string;
	name?: string;
	members: string[];
	memberNames?: Record<string, string>;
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

function toWireConversation(decoded: DecodedChatConversation): WireConversation {
	const memberNames = decoded.memberDirectory.length
		? Object.fromEntries(decoded.memberDirectory.map((m) => [m.id, m.name]))
		: undefined;
	return {
		id: decoded.conversation.id,
		kind: decoded.conversation.kind,
		name: decoded.conversation.name,
		members: decoded.conversation.members,
		...(memberNames ? { memberNames } : {}),
		lastMessageAt: decoded.lastMessageAt,
		hasMessages: decoded.hasMessages,
		isMember: decoded.isMember,
		...(decoded.projectId ? { projectId: decoded.projectId } : {}),
		...(decoded.teamId ? { teamId: decoded.teamId } : {})
	};
}

function toWireMessage(decoded: DecodedChatMessage): WireMessage {
	const { message, senderDisplayName, rawBody } = decoded;
	return {
		id: message.id,
		conversationId: message.conversation_id,
		from: message.from,
		...(senderDisplayName ? { fromName: senderDisplayName } : {}),
		kind: message.kind,
		body: rawBody,
		at: message.created_at,
		attachments: message.attachment_meta ? [...message.attachment_meta] : [],
		threadRootId: message.thread_root_id,
		alsoInChannel: message.also_in_channel === true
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
	const decodedConvs = Array.isArray(rawConvs)
		? rawConvs.map((entry) => decodeChatConversation(entry, 'dm'))
		: [];
	if (!Array.isArray(rawConvs) || decodedConvs.some((conv) => conv === undefined)) {
		throw {
			source: 'api',
			code: 'unavailable',
			message: 'Conversations could not be loaded.'
		} satisfies AppError;
	}
	const authorized = decodedConvs
		.filter((conv): conv is DecodedChatConversation => conv !== undefined)
		.map(toWireConversation);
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
					.map((item) => decodeChatMessage(item, { requireConversationId: true }))
					.filter(
						(decoded): decoded is DecodedChatMessage => decoded?.message.conversation_id === conv.id
					)
					.map(toWireMessage);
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
