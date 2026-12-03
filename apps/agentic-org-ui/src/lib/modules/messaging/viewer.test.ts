// TASK-419: Chat is read as the signed-in viewer (`ctx.actor`); owner-only reading applies only to the owner.
import { describe, expect, it } from 'vitest';
import { composerState, mentionOptions, othersThan, sidebar } from './model';
import { ctxAs, fresh } from './testkit';
import type { Conversation } from './types';

const owner = ctxAs();
const person = owner.members.find((m) => m.kind === 'person' && !m.owner)!.id;
const other = owner.members.find((m) => m.id !== person && !m.owner && !m.former)!;
const base = fresh();
const dm = (id: string, members: string[]): Conversation => ({
	...base.conversations.find((c) => c.kind === 'dm')!,
	id,
	members
});
const state = {
	...base,
	conversations: [
		...base.conversations,
		dm('dm-mine', [person, other.id]),
		dm('dm-not-mine', [owner.orgOwner, other.id])
	]
};

describe('Chat as a plain member', () => {
	const ctx = ctxAs(person);
	const bar = sidebar(state, ctx);

	it('lists her own DM under DMs, titled with the other person, and lets her write there', () => {
		const row = bar.dms.find((r) => r.conversation.id === 'dm-mine');
		expect(row?.title).toBe(other.name);
		expect(row?.readingAsOwner).toBe(false);
		expect(composerState(state, ctx, row!.conversation, true).canWrite).toBe(true);
	});

	it('never lists a conversation she is not in, and has no owner group', () => {
		const all = [...bar.channels, ...bar.dms, ...bar.asOwner].map((r) => r.conversation);
		expect(all.some((c) => c.id === 'dm-not-mine')).toBe(false);
		expect(all.every((c) => c.members.includes(person))).toBe(true);
		expect(bar.asOwner).toEqual([]);
	});
});

describe('who a plain member can message', () => {
	const ctx = ctxAs(person);
	const handleOf = (id: string) => ctx.members.find((m) => m.id === id)!.handle;
	it('offers the owner for a new message and an @mention, never herself', () => {
		const dmIds = othersThan(ctx.members, ctx.actor).map((m) => m.id);
		expect(dmIds).toContain(ctx.orgOwner);
		expect(dmIds).not.toContain(person);
		const mine = state.conversations.find((c) => c.id === 'dm-mine')!;
		const mentionIds = mentionOptions(ctx, mine, '').map((m) => m.handle);
		expect(mentionIds).toContain(handleOf(ctx.orgOwner));
		expect(mentionIds).not.toContain(handleOf(person));
	});
});

describe('Chat as the owner', () => {
	it("still reads others' conversations read-only in the owner group", () => {
		const bar = sidebar(state, owner);
		const row = bar.asOwner.find((r) => r.conversation.id === 'dm-mine');
		expect(row?.readingAsOwner).toBe(true);
		expect(composerState(state, owner, row!.conversation, true).canWrite).toBe(false);
	});
});
