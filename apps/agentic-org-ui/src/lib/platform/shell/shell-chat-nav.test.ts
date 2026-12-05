import { beforeEach, describe, expect, it, vi } from 'vitest';

const conversations: { id: string; kind: string; archived: boolean; members: string[] }[] = [];
const listConversations = vi.fn(async () => [...conversations]);
const snapshot = vi.fn(async () => ({ state: { conversations } }));
const send = vi.fn();

vi.mock('$lib/modules/messaging/api', () => ({
	chatApi: { listConversations, snapshot },
	sender: () => send
}));

import { findTessDmId, resolveMemberDmId } from './shell-chat-nav';

const dm = (id: string, members: string[], archived = false) => ({
	id,
	kind: 'dm',
	archived,
	members
});

beforeEach(() => {
	conversations.length = 0;
	listConversations.mockClear();
	snapshot.mockClear();
	send.mockReset();
	send.mockResolvedValue({ conversation_id: 'new-dm' });
});

describe('resolveMemberDmId', () => {
	it('uses lightweight listConversations metadata without triggering full snapshot history reads', async () => {
		conversations.push(dm('tess-dm', ['owner', 'tess-1']));
		const tess = await findTessDmId('org', {
			members: [{ id: 'tess-1', name: 'Tess', kind: 'agent' }]
		} as never);
		expect(tess).toBe('tess-dm');
		expect(listConversations).toHaveBeenCalledWith('org');
		expect(snapshot).not.toHaveBeenCalled();

		await resolveMemberDmId('org', 'owner', 'tess-1');
		expect(listConversations).toHaveBeenCalledTimes(2);
		expect(snapshot).not.toHaveBeenCalled();
	});
	it('member messaging the owner never opens the owner’s DM with someone else', async () => {
		conversations.push(dm('owner-other', ['owner', 'other']));
		const id = await resolveMemberDmId('org', 'member', 'owner');
		expect(id).toBe('new-dm');
		expect(send).toHaveBeenCalledWith({ method: 'dm.open', members: ['owner'] });
	});

	it('member messaging the owner reuses their own member↔owner DM', async () => {
		conversations.push(dm('owner-other', ['owner', 'other']), dm('mine', ['member', 'owner']));
		expect(await resolveMemberDmId('org', 'member', 'owner')).toBe('mine');
		expect(send).not.toHaveBeenCalled();
	});

	it('owner messaging a member opens the owner↔member DM, not a DM between two others', async () => {
		conversations.push(dm('a-b', ['member', 'other']), dm('o-m', ['owner', 'member']));
		expect(await resolveMemberDmId('org', 'owner', 'member')).toBe('o-m');
	});

	it('owner messaging a member creates the DM when only others’ DMs exist', async () => {
		conversations.push(dm('a-b', ['member', 'other']));
		expect(await resolveMemberDmId('org', 'owner', 'member')).toBe('new-dm');
		expect(send).toHaveBeenCalledTimes(1);
	});

	it('opens nothing without a known viewer', async () => {
		conversations.push(dm('a-b', ['member', 'other']));
		expect(await resolveMemberDmId('org', undefined, 'member')).toBeUndefined();
		expect(send).not.toHaveBeenCalled();
	});
});
