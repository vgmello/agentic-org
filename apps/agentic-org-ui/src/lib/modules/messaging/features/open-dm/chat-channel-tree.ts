import type { ConversationRow } from '$lib/modules/messaging/model';

export interface NestedChannelItem {
	row: ConversationRow;
	/** Suffix after `<parent>-` shown under the parent channel. */
	displayName: string;
}

export interface ChannelTreeNode {
	row: ConversationRow;
	kids: NestedChannelItem[];
}

export function channelRawName(row: ConversationRow): string {
	return row.conversation.name ?? (row.title.startsWith('#') ? row.title.slice(1) : row.title);
}

/**
 * One-level hyphenated channel nesting (prototype v6 `e6f5d7847`):
 * a channel whose name extends another channel's name (`<parent>-<rest>`) nests under the
 * shortest matching parent channel, strictly one level deep.
 */
export function parentChannelOf(
	row: ConversationRow,
	rows: readonly ConversationRow[]
): ConversationRow | undefined {
	const name = channelRawName(row);
	if (!name) return undefined;
	let best: ConversationRow | undefined;
	let bestLen = Infinity;
	for (const candidate of rows) {
		if (candidate.conversation.id === row.conversation.id) continue;
		const candidateName = channelRawName(candidate);
		if (!candidateName) continue;
		if (name.startsWith(`${candidateName}-`) && candidateName.length < bestLen) {
			best = candidate;
			bestLen = candidateName.length;
		}
	}
	return best;
}

export function buildChannelTree(rows: readonly ConversationRow[]): ChannelTreeNode[] {
	const parentIdByChannel = new Map<string, string | undefined>();
	for (const row of rows) {
		parentIdByChannel.set(row.conversation.id, parentChannelOf(row, rows)?.conversation.id);
	}
	const roots: ChannelTreeNode[] = [];
	for (const row of rows) {
		if (parentIdByChannel.get(row.conversation.id)) continue;
		const prefixLen = channelRawName(row).length + 1;
		const kids: NestedChannelItem[] = [];
		for (const candidate of rows) {
			if (parentIdByChannel.get(candidate.conversation.id) !== row.conversation.id) continue;
			const full = channelRawName(candidate);
			kids.push({
				row: candidate,
				displayName: full.slice(prefixLen) || full
			});
		}
		roots.push({ row, kids });
	}
	return roots;
}
