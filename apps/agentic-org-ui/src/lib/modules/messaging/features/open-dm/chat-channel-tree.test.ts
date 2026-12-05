import { describe, expect, it } from 'vitest';
import type { ConversationRow } from '$lib/modules/messaging/model';
import { buildChannelTree, parentChannelOf } from './chat-channel-tree';

function channelRow(name: string): ConversationRow {
	return {
		conversation: {
			id: `c-${name}`,
			kind: 'channel',
			name,
			members: ['owner'],
			created_at: '2026-12-01T00:00:00Z'
		},
		title: `#${name}`,
		unread: 0,
		mentions: 0,
		readingAsOwner: false
	};
}

describe('chat-channel-tree (one-level hyphenated channel nesting)', () => {
	it('nests channels extending another channel name with a hyphen and strips the prefix', () => {
		const rows = [
			channelRow('agentic-org-v1'),
			channelRow('agentic-org-v1-design'),
			channelRow('agentic-org-v1-tech'),
			channelRow('general'),
			channelRow('release-v1')
		];

		const tree = buildChannelTree(rows);
		expect(tree.map((n) => n.row.conversation.name)).toEqual([
			'agentic-org-v1',
			'general',
			'release-v1'
		]);
		expect(tree[0].kids.map((k) => [k.row.conversation.name, k.displayName])).toEqual([
			['agentic-org-v1-design', 'design'],
			['agentic-org-v1-tech', 'tech']
		]);
		expect(tree[1].kids).toEqual([]);
		expect(tree[2].kids).toEqual([]);
	});

	it('keeps nesting strictly one level deep by choosing the shortest matching prefix', () => {
		const rows = [
			channelRow('agentic-org'),
			channelRow('agentic-org-v1'),
			channelRow('agentic-org-v1-tech')
		];

		expect(parentChannelOf(rows[2], rows)?.conversation.name).toBe('agentic-org');
		const tree = buildChannelTree(rows);
		expect(tree).toHaveLength(1);
		expect(tree[0].row.conversation.name).toBe('agentic-org');
		expect(tree[0].kids.map((k) => [k.row.conversation.name, k.displayName])).toEqual([
			['agentic-org-v1', 'v1'],
			['agentic-org-v1-tech', 'v1-tech']
		]);
	});

	it('does not nest channels when the prefix does not match on a hyphen boundary', () => {
		const rows = [channelRow('ops'), channelRow('ops2'), channelRow('ops-alerts')];
		const tree = buildChannelTree(rows);
		expect(tree.map((n) => n.row.conversation.name)).toEqual(['ops', 'ops2']);
		expect(tree[0].kids.map((k) => k.displayName)).toEqual(['alerts']);
	});
});
