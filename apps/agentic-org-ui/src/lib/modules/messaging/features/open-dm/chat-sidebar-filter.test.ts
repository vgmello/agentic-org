import { describe, expect, it } from 'vitest';
import type { ChatMember } from '$lib/modules/messaging/engine';
import type { ConversationRow, Sidebar } from '$lib/modules/messaging/model';
import { filterChatSidebar } from './chat-sidebar-filter';

const row = (
	id: string,
	kind: 'channel' | 'dm',
	title: string,
	other?: ChatMember
): ConversationRow => ({
	conversation: {
		id,
		kind,
		name: kind === 'channel' ? title.slice(1) : undefined,
		members: other ? ['owner', other.id] : ['owner'],
		created_at: '2026-12-01T00:00:00Z'
	},
	title,
	unread: 0,
	mentions: 0,
	...(other ? { other } : {}),
	readingAsOwner: false
});

const members: ChatMember[] = [
	{ id: 'owner', kind: 'person', name: 'Owner', handle: 'owner', owner: true },
	{ id: 'sam', kind: 'agent', name: 'Sam Okafor', handle: 'sam' },
	{ id: 'noor', kind: 'agent', name: 'Noor Haddad', handle: 'noor' },
	{ id: 'kai', kind: 'agent', name: 'Kai Patel', handle: 'kai' }
];

const bar: Sidebar = {
	needsYou: [],
	mentions: [],
	threads: [],
	channels: [row('c-general', 'channel', '#general')],
	dms: [
		row('c-dm-sam', 'dm', 'Sam Okafor', members[1]),
		row('c-dm-noor', 'dm', 'Noor Haddad', members[2])
	],
	asOwner: [
		{
			...row('c-dm-sam-noor', 'dm', 'Sam Okafor, Noor Haddad'),
			readingAsOwner: true
		}
	]
};

describe('filterChatSidebar', () => {
	it('omits !is_member asOwner conversations and hides closed DMs when not filtering', () => {
		const res = filterChatSidebar(bar, members, '', 'owner', new Set(['c-dm-sam']));
		expect(res.channels.map((r) => r.conversation.id)).toEqual(['c-general']);
		expect(res.dms.map((r) => r.conversation.id)).toEqual(['c-dm-noor']);
		expect(res.total).toBe(2);
	});

	it('includes closed DMs while finding so the user can reopen them, and never matches asOwner', () => {
		const foundClosed = filterChatSidebar(bar, members, 'sam', 'owner', new Set(['c-dm-sam']));
		expect(foundClosed.dms.map((r) => r.conversation.id)).toEqual(['c-dm-sam']);
		expect(foundClosed.total).toBe(1);

		const quick = filterChatSidebar(bar, members, 'kai', 'owner', new Set(['c-dm-sam']));
		expect(quick.total).toBe(0);
		expect(quick.quickDmCandidates.map((m) => m.id)).toEqual(['kai']);
	});
});
