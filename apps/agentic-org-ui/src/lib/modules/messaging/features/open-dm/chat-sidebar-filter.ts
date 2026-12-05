import type { ChatMember } from '$lib/modules/messaging/engine';
import { othersThan, type ConversationRow, type Sidebar } from '$lib/modules/messaging/model';

export interface FilteredChatSidebar {
	channels: ConversationRow[];
	dms: ConversationRow[];
	total: number;
	quickDmCandidates: ChatMember[];
}

export function filterChatSidebar(
	bar: Sidebar,
	members: readonly ChatMember[],
	rawQuery: string,
	viewer: string,
	closedDmIds?: ReadonlySet<string>
): FilteredChatSidebar {
	const q = rawQuery.trim().toLowerCase();
	if (!q) {
		const dms = closedDmIds?.size
			? bar.dms.filter((r) => !(r.conversation.kind === 'dm' && closedDmIds.has(r.conversation.id)))
			: bar.dms;
		return {
			channels: bar.channels,
			dms,
			total: bar.channels.length + dms.length,
			quickDmCandidates: []
		};
	}
	const matchesRow = (r: ConversationRow) =>
		r.title.toLowerCase().includes(q) ||
		Boolean(r.other?.name.toLowerCase().includes(q)) ||
		Boolean(r.other?.handle.toLowerCase().includes(q));
	const channels = bar.channels.filter(matchesRow);
	// Finding matches even closed DMs so the user can jump back into and reopen them.
	const dms = bar.dms.filter(matchesRow);
	const total = channels.length + dms.length;
	const quickDmCandidates =
		total === 0
			? othersThan(members, viewer)
					.filter((m) => m.name.toLowerCase().includes(q) || m.handle.toLowerCase().includes(q))
					.slice(0, 4)
			: [];
	return { channels, dms, total, quickDmCandidates };
}
