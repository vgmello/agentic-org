// T-A614: channel controls the server cannot perform are not offered; the picker follows the viewer.
import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import {
	ALL_CHANNEL_OPS,
	NO_CHANNEL_OPS,
	type ChannelOps,
	channelCandidates,
	channelOps
} from '../../channel-edit';
import { createHttpChatApi } from '../../http-api';
import { ctxAs, fresh } from '../../testkit';
import type { Conversation } from '../../types';
import MembersPanel from './MembersPanel.svelte';

const base = ctxAs();
// A former member, so the picker test can fail when former members are not filtered out.
const owner = {
	...base,
	members: [
		...base.members,
		{
			...base.members.find((m) => m.kind === 'person' && !m.owner)!,
			id: 'gone-1',
			name: 'Gone',
			handle: 'gone',
			former: true
		}
	]
};
const person = owner.members.find((m) => m.kind === 'person' && !m.owner && !m.former)!;
const agent = owner.members.find((m) => m.kind === 'agent' && !m.former)!;
const channel: Conversation = {
	...fresh().conversations.find((c) => c.kind === 'channel' && !c.auto)!,
	id: 'c-test',
	name: 'plain',
	auto: undefined,
	archived: false,
	members: [owner.orgOwner, person.id, agent.id]
};

const httpApi = createHttpChatApi({
	http: {} as GatewayHttpTransport,
	subscribe: () => () => {}
});

const panelHtml = (ops?: ChannelOps) =>
	render(MembersPanel, {
		props: {
			conversation: channel,
			ctx: owner,
			chatState: fresh(),
			ops,
			projectName: () => undefined,
			onclose: () => {},
			onmute: () => {},
			onrename: () => {},
			onaddpeople: () => {},
			onremove: () => {},
			onarchive: () => {}
		}
	}).body;

describe('channel controls follow what the chat API can perform', () => {
	it('the HTTP API supports none of the channel edits, pin, hand back or invitation request', () => {
		expect(channelOps(httpApi)).toEqual({
			rename: false,
			archive: false,
			addMember: false,
			removeMember: false,
			pin: false,
			handBack: false,
			requestInvitation: false
		});
		expect(httpApi.supports('channel.join')).toBe(true);
	});
	it('an API that does not report support (the mock engine) keeps all four', () => {
		expect(channelOps({})).toEqual(ALL_CHANNEL_OPS);
	});
	it('the members panel renders none of the four with the HTTP API', () => {
		const html = panelHtml(channelOps(httpApi));
		expect(html).not.toContain('Remove');
		expect(html).not.toContain('Add people');
		expect(html).not.toContain('Rename');
		expect(html).not.toContain('Archive');
	});
	it('the members panel renders all four with the mock engine', () => {
		const html = panelHtml(channelOps({}));
		expect(html).toContain('Remove');
		expect(html).toContain('Add people');
		expect(html).toContain('Rename');
		expect(html).toContain('Archive');
	});
});

describe('a caller that omits ops', () => {
	it('gets no channel controls', () => {
		const html = panelHtml();
		expect(NO_CHANNEL_OPS).toEqual(channelOps(httpApi));
		expect(html).not.toContain('Remove');
		expect(html).not.toContain('Add people');
		expect(html).not.toContain('Rename');
		expect(html).not.toContain('Archive');
	});
});

describe('channel member picker (ChannelDialog offers channelCandidates)', () => {
	const ids = (viewer: string) => channelCandidates(owner.members, viewer).map((m) => m.id);
	it('for a plain member includes the owner and leaves her out', () => {
		const shown = ids(person.id);
		expect(shown).toContain(owner.orgOwner);
		expect(shown).not.toContain(person.id);
	});
	it('for the owner leaves the owner out', () => {
		const shown = ids(owner.orgOwner);
		expect(shown).not.toContain(owner.orgOwner);
		expect(shown).toContain(person.id);
	});
	it('never offers former members', () => {
		const former = owner.members.filter((m) => m.former).map((m) => m.id);
		expect(former).toContain('gone-1');
		expect(ids(person.id).filter((id) => former.includes(id))).toEqual([]);
	});
});
