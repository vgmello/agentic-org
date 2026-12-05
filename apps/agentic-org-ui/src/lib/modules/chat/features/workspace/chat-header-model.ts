import type {
	ChatContext,
	ChatMessage,
	ChatState,
	ChatView,
	Conversation
} from '$lib/modules/messaging';
import { PRESENCE_WORD, waitingOnOwner } from '$lib/modules/messaging/model';
import type { AttachmentMeta } from '$lib/platform/http/attachments';
import type { InboxItem } from '$lib/platform/workspace/inbox-types';
import type {
	ExternalSessionSummary,
	LeaseState,
	PresenceId
} from '$lib/platform/workspace/presence';
import type { Member, OrgSnapshot } from '$lib/proto';
import { followsWords } from '../../helpers';

export interface ChannelProjectLink {
	id: string;
	name: string;
	href: string;
}

export interface DmPeerHeaderInfo {
	member: { id: string; name: string; kind: 'agent' | 'person' };
	role?: string;
	kindWord: string;
	presence?: PresenceId;
	presenceWord?: string;
	remote?: LeaseState;
	connectionSummary?: string;
}

export interface DmElsewhereRequest {
	id: string;
	title: string;
	source: string;
	href: string;
}

export interface DmRequestsSummary {
	hereCount: number;
	firstHereId?: string;
	elsewhereCount: number;
	elsewhereItems: DmElsewhereRequest[];
	hereLabel?: string;
	elsewhereLabel?: string;
	compactElsewhereLabel?: string;
	elsewhereHref: string;
}

export interface ConversationHeaderMeta {
	description?: string;
	projectLink?: ChannelProjectLink;
	memberCount: number;
	membersLabel?: string;
	dmPeer?: DmPeerHeaderInfo;
	dmRequests?: DmRequestsSummary;
	readingAsOwner: boolean;
	isAgentPair: boolean;
	followsLabel?: string;
	archived: boolean;
}

export interface ConversationFileEntry {
	id: string;
	attachment: AttachmentMeta;
	messageId: string;
	senderId: string;
	createdAt: string;
	inThread: boolean;
}

const VIEW_DESCRIPTIONS: Partial<Record<ChatView['type'], string>> = {
	mentions: 'Messages that ask you something or name you',
	threads: 'Messages continued in a thread'
};

const LEASE_LABEL: Record<LeaseState, string> = {
	active: 'active',
	expiring: 'expiring soon',
	expired: 'expired'
};

function plural(n: number, one: string, many: string): string {
	return `${n} ${n === 1 ? one : many}`;
}

function humanizeRoleKey(role: string | undefined): string | undefined {
	const trimmed = role?.trim();
	if (!trimmed) return undefined;
	if (!trimmed.includes('_')) return trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
	return trimmed
		.split('_')
		.filter(Boolean)
		.map((part) => part.charAt(0).toUpperCase() + part.slice(1))
		.join(' ');
}

/** Resolves a member's human-readable role from existing OrgSnapshot fields (never inventing fields). */
export function resolveMemberRole(member: Member | undefined): string | undefined {
	if (!member) return undefined;
	const title = member.agent?.title?.trim() || member.title_in_team?.trim();
	if (title) return title;
	const role = humanizeRoleKey(member.agent?.role);
	if (role) return role;
	return member.owner ? 'Owner' : undefined;
}

function formatConnectionSummary(session: ExternalSessionSummary | undefined): string | undefined {
	if (!session) return undefined;
	const parts = [
		'External',
		session.harness?.trim(),
		session.connected_office_name?.trim(),
		LEASE_LABEL[session.lease_state]
	].filter(Boolean);
	return parts.join(' · ');
}

function extractChatMessageId(item: InboxItem): string | undefined {
	if (item.open?.path) {
		try {
			const url = new URL(item.open.path, 'http://local.invalid');
			if (url.pathname === '/chat') {
				const messageId = url.searchParams.get('m')?.trim();
				if (messageId) return messageId;
			}
		} catch {
			// Ignore malformed path; fall back to item id matching below.
		}
	}
	const parts = item.id.split(':msg:');
	return parts.length === 2 && parts[1] ? parts[1] : undefined;
}

function resolveDmRequests(
	conversation: Conversation,
	peerId: string,
	chatState: ChatState,
	ctx: ChatContext,
	inboxItems: readonly InboxItem[]
): DmRequestsSummary {
	const hereMessages = chatState.messages
		.filter((m) => m.conversation_id === conversation.id && waitingOnOwner(m, ctx))
		.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
	const hereIds = new Set(hereMessages.map((m) => m.id));

	const seenMessageIds = new Set<string>(hereIds);
	const elsewhereItems: DmElsewhereRequest[] = [];

	for (const item of inboxItems) {
		if (item.state !== 'open' || item.who.id !== peerId) continue;
		const linkedMessageId = extractChatMessageId(item);
		if (linkedMessageId && hereIds.has(linkedMessageId)) continue;
		if (linkedMessageId) seenMessageIds.add(linkedMessageId);
		elsewhereItems.push({
			id: item.id,
			title: item.title,
			source: item.source,
			href: `/inbox?item=${encodeURIComponent(item.id)}`
		});
	}

	// Also merge any open asks from this peer in other loaded conversations not already represented by Inbox items.
	for (const m of chatState.messages) {
		if (m.conversation_id === conversation.id || m.from !== peerId) continue;
		if (!waitingOnOwner(m, ctx) || seenMessageIds.has(m.id)) continue;
		seenMessageIds.add(m.id);
		elsewhereItems.push({
			id: m.id,
			title: m.body.trim().slice(0, 80) || 'Pending request',
			source: 'Chat',
			href: '/inbox'
		});
	}

	const hereCount = hereMessages.length;
	const elsewhereCount = elsewhereItems.length;
	const hereLabel = hereCount > 0 ? `${plural(hereCount, 'request', 'requests')} here` : undefined;
	const elsewhereLabel =
		elsewhereCount > 0
			? hereCount > 0
				? `${elsewhereCount} more in Inbox`
				: `${plural(elsewhereCount, 'request', 'requests')} in Inbox`
			: undefined;
	const compactElsewhereLabel =
		elsewhereCount > 0
			? hereCount > 0
				? `${elsewhereCount} more`
				: `${elsewhereCount} in Inbox`
			: undefined;
	const elsewhereHref = elsewhereItems.length === 1 ? elsewhereItems[0].href : '/inbox';

	return {
		hereCount,
		firstHereId: hereMessages[0]?.id,
		elsewhereCount,
		elsewhereItems,
		hereLabel,
		elsewhereLabel,
		compactElsewhereLabel,
		elsewhereHref
	};
}

/**
 * Computes one-line Chat header metadata, channel project link, DM peer badge/requests,
 * and Details drawer fields from real loaded Chat + OrgSnapshot + Inbox data.
 */
export function resolveConversationHeaderMeta(input: {
	view: ChatView;
	searching: boolean;
	conversation: Conversation | undefined;
	chatState: ChatState;
	ctx: ChatContext;
	snapshot: OrgSnapshot;
	inboxItems?: readonly InboxItem[];
}): ConversationHeaderMeta {
	const { view, searching, conversation, chatState, ctx, snapshot, inboxItems = [] } = input;
	if (searching || !conversation) {
		return {
			description: searching ? undefined : VIEW_DESCRIPTIONS[view.type],
			memberCount: 0,
			readingAsOwner: false,
			isAgentPair: false,
			archived: false
		};
	}

	const memberCount = conversation.members.length;
	const membersLabel = memberCount > 0 ? plural(memberCount, 'member', 'members') : undefined;
	const readingAsOwner =
		ctx.actor === ctx.orgOwner &&
		(conversation.is_member === false || !conversation.members.includes(ctx.actor));
	const archived = Boolean(conversation.archived);
	const followsLabel = followsWords(conversation, snapshot);

	if (conversation.kind === 'channel') {
		const auto = conversation.auto;
		const project =
			auto?.type === 'project'
				? snapshot.projects?.find((p) => p.id === auto.project_id)
				: undefined;
		const projectLink = project
			? {
					id: project.id,
					name: project.name,
					href: `/projects/${encodeURIComponent(project.id)}`
				}
			: undefined;
		// Auto project channels read ProjectSummary.description; manual channels omit gracefully when purpose is absent.
		const baseDescription =
			project?.description?.trim() || conversation.purpose?.trim() || undefined;
		const description = archived
			? baseDescription
				? `${baseDescription} · Archived`
				: 'Archived'
			: baseDescription;
		return {
			description,
			projectLink,
			memberCount,
			membersLabel,
			readingAsOwner,
			isAgentPair: false,
			followsLabel,
			archived
		};
	}

	if (conversation.kind === 'dm') {
		if (readingAsOwner) {
			const isAgentPair =
				conversation.members.length === 2 &&
				conversation.members.every((id) => ctx.members.find((m) => m.id === id)?.kind === 'agent');
			return {
				description: isAgentPair ? 'Between agents' : undefined,
				memberCount,
				membersLabel,
				readingAsOwner: true,
				isAgentPair,
				archived
			};
		}

		const otherId = conversation.members.find((id) => id !== ctx.actor);
		const chatMember = otherId ? ctx.members.find((m) => m.id === otherId) : undefined;
		if (!chatMember) {
			return {
				memberCount,
				membersLabel,
				readingAsOwner: false,
				isAgentPair: false,
				archived
			};
		}
		const orgMember = snapshot.members.find((m) => m.id === chatMember.id);
		const role = resolveMemberRole(orgMember);
		const kindWord = chatMember.kind === 'agent' ? 'Agent' : orgMember?.owner ? 'Owner' : 'Person';
		const presence = chatMember.kind === 'agent' ? chatState.presence[chatMember.id] : undefined;
		const externalSession = chatState.external_sessions?.[chatMember.id];
		const dmPeer: DmPeerHeaderInfo = {
			member: { id: chatMember.id, name: chatMember.name, kind: chatMember.kind },
			role,
			kindWord,
			presence,
			presenceWord: presence ? PRESENCE_WORD[presence] : undefined,
			remote: externalSession?.lease_state,
			connectionSummary:
				chatMember.kind === 'agent' ? formatConnectionSummary(externalSession) : undefined
		};
		const baseDescription =
			chatMember.kind === 'agent' ? [role, 'Agent'].filter(Boolean).join(' · ') : role;
		const description = archived
			? baseDescription
				? `${baseDescription} · Archived`
				: 'Archived'
			: baseDescription;
		const dmRequests = resolveDmRequests(conversation, chatMember.id, chatState, ctx, inboxItems);

		return {
			description,
			memberCount,
			membersLabel,
			dmPeer,
			dmRequests,
			readingAsOwner: false,
			isAgentPair: false,
			archived
		};
	}

	return {
		description: archived ? 'Archived' : undefined,
		memberCount,
		membersLabel,
		readingAsOwner,
		isAgentPair: false,
		archived
	};
}

/** Collects every canonical file attachment posted in a conversation (newest first). */
export function collectConversationFiles(
	messages: readonly ChatMessage[],
	conversationId: string
): ConversationFileEntry[] {
	const entries: ConversationFileEntry[] = [];
	const sorted = messages
		.filter((m) => m.conversation_id === conversationId)
		.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
	for (const m of sorted) {
		const inThread = Boolean(m.thread_root_id);
		for (const attachment of m.attachment_meta ?? []) {
			entries.push({
				id: `${m.id}:${attachment.id}`,
				attachment,
				messageId: m.id,
				senderId: m.from,
				createdAt: m.created_at,
				inThread
			});
		}
		for (const attachment of m.answer?.attachment_meta ?? []) {
			entries.push({
				id: `${m.id}:ans:${attachment.id}`,
				attachment,
				messageId: m.id,
				senderId: m.answer?.by ?? m.from,
				createdAt: m.answer?.at ?? m.created_at,
				inThread
			});
		}
	}
	return entries;
}
