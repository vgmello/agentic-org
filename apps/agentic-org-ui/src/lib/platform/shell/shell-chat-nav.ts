import type { OrgSnapshot } from '$lib/proto';

function isTessMember(m: OrgSnapshot['members'][number]): boolean {
	return (
		m.name.toLowerCase().includes('tess') ||
		m.agent?.messaging_name?.toLowerCase() === 'tess' ||
		Boolean(m.agent?.role?.toLowerCase().includes('chief of staff'))
	);
}

/** Resolve Tess's active DM conversation ID lazily without eagerly bundling messaging code. */
export async function findTessDmId(
	organizationId: string,
	snapshot?: OrgSnapshot
): Promise<string | undefined> {
	try {
		const { chatApi } = await import('$lib/modules/messaging/api');
		const conversations = chatApi.listConversations
			? await chatApi.listConversations(organizationId)
			: (await chatApi.snapshot(organizationId)).state.conversations;
		const tessMember = (snapshot?.members ?? []).find((m) => isTessMember(m));
		const tessDm = conversations.find(
			(c) =>
				c.kind === 'dm' &&
				!c.archived &&
				(Boolean(tessMember && c.members.includes(tessMember.id)) ||
					Boolean(c.name?.toLowerCase().includes('tess')))
		);
		return tessDm?.id;
	} catch {
		return undefined;
	}
}

/**
 * Find or open the 1:1 DM between the viewer and a member, returning its conversation ID if available.
 * Only a DM whose members are exactly {viewer, target} qualifies, so a DM between the target and
 * someone else is never picked. Without a known viewer nothing is opened.
 */
export async function resolveMemberDmId(
	organizationId: string,
	viewerId: string | undefined,
	memberId: string
): Promise<string | undefined> {
	if (!viewerId || viewerId === memberId) return undefined;
	try {
		const { chatApi, sender } = await import('$lib/modules/messaging/api');
		const conversations = chatApi.listConversations
			? await chatApi.listConversations(organizationId)
			: (await chatApi.snapshot(organizationId)).state.conversations;
		const existing = conversations.find(
			(c) =>
				c.kind === 'dm' &&
				!c.archived &&
				c.members.length === 2 &&
				c.members.includes(viewerId) &&
				c.members.includes(memberId)
		);
		if (existing) return existing.id;
		const accepted = await sender(organizationId)({ method: 'dm.open', members: [memberId] });
		return accepted.conversation_id;
	} catch {
		return undefined;
	}
}
