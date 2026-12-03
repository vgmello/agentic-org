import { beforeEach, describe, expect, it, vi } from 'vitest';

const conversations: { id: string; kind: string; archived: boolean; members: string[] }[] = [];
const send = vi.fn();

vi.mock('$lib/modules/messaging/api', () => ({
	chatApi: { snapshot: async () => ({ state: { conversations } }) },
	sender: () => send
}));

import { resolveMemberDmId } from './shell-chat-nav';

const dm = (id: string, members: string[], archived = false) => ({
	id,
	kind: 'dm',
	archived,
	members
});

beforeEach(() => {
	conversations.length = 0;
	send.mockReset();
	send.mockResolvedValue({ conversation_id: 'new-dm' });
});

describe('resolveMemberDmId', () => {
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
