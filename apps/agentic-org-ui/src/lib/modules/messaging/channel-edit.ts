import type { ChatApi } from './api';
import { othersThan } from './model-composer';
import type { ChatMember } from './rules';

/** Which channel edits the chat API can perform, so the UI offers no control that always errors. */
export interface ChannelOps {
	rename: boolean;
	archive: boolean;
	addMember: boolean;
	removeMember: boolean;
	pin: boolean;
	handBack: boolean;
	requestInvitation: boolean;
}

export const ALL_CHANNEL_OPS: ChannelOps = {
	rename: true,
	archive: true,
	addMember: true,
	removeMember: true,
	pin: true,
	handBack: true,
	requestInvitation: true
};

/** The fail-safe default: a caller that does not say what is supported gets no channel controls. */
export const NO_CHANNEL_OPS: ChannelOps = {
	rename: false,
	archive: false,
	addMember: false,
	removeMember: false,
	pin: false,
	handBack: false,
	requestInvitation: false
};

/** An API that does not say what it supports (the e2e mock engine) supports everything. */
export const channelOps = (api: Pick<ChatApi, 'supports'>): ChannelOps => {
	const can = (method: Parameters<NonNullable<ChatApi['supports']>>[0]) =>
		api.supports?.(method) ?? true;
	return {
		rename: can('channel.rename'),
		archive: can('channel.archive'),
		addMember: can('channel.add_member'),
		removeMember: can('channel.remove_member'),
		pin: can('chat.pin'),
		handBack: can('chat.hand_back'),
		requestInvitation: can('channel.request_invitation')
	};
};

/** Who ChannelDialog offers: everyone current except the viewer, who is already in the channel. The owner is offered. */
export const channelCandidates = (members: readonly ChatMember[], viewer: string | undefined) =>
	othersThan(members, viewer);
