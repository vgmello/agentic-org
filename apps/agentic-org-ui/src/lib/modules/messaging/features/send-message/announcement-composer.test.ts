import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import { decodeDeliveredBecause } from '$lib/platform/http/delivery-reason';
import { ANNOUNCEMENT_REASONS, REASON_LABEL, type Conversation } from '../../types';
import type { ChatContext } from '../../engine';
import AnnouncementOptions from './AnnouncementOptions.svelte';
import Composer from './Composer.svelte';
import { composerValidationError } from './composer-helpers';

const ctx: ChatContext = {
	actor: 'you',
	surface: 'app',
	orgOwner: 'you',
	now: '2026-12-04T12:00:00.000Z',
	members: [
		{ id: 'you', kind: 'person', name: 'Owner', handle: 'owner' },
		{ id: 'ada', kind: 'agent', name: 'Ada', handle: 'ada' }
	],
	teams: [],
	projects: []
};

const channelConv: Conversation = {
	id: 'c-general',
	kind: 'channel',
	name: 'general',
	members: ['you', 'ada'],
	created_at: '2026-12-01T00:00:00.000Z'
};

const dmConv: Conversation = {
	id: 'c-dm-ada',
	kind: 'dm',
	members: ['you', 'ada'],
	created_at: '2026-12-01T00:00:00.000Z'
};

describe('announcement composer controls and delivery reason decoder', () => {
	it('renders the Announcement toggle only for channel composers with allowAnnouncement', () => {
		const channelHtml = render(Composer, {
			props: {
				placeholder: 'Message #general',
				canWrite: true,
				conversation: channelConv,
				ctx,
				resetKey: channelConv.id,
				allowAnnouncement: true,
				onsend: () => true
			}
		}).body;
		expect(channelHtml).toContain('Announcement');
		expect(channelHtml).not.toContain('Select a reason');

		const dmHtml = render(Composer, {
			props: {
				placeholder: 'Message Ada',
				canWrite: true,
				conversation: dmConv,
				ctx,
				resetKey: dmConv.id,
				allowAnnouncement: true,
				onsend: () => true
			}
		}).body;
		expect(dmHtml).not.toContain('Announcement');

		const threadHtml = render(Composer, {
			props: {
				placeholder: 'Reply in thread',
				canWrite: true,
				conversation: channelConv,
				ctx,
				resetKey: 'thread-1',
				allowAnnouncement: false,
				onsend: () => true
			}
		}).body;
		expect(threadHtml).not.toContain('Announcement');
	});

	it('renders all ANNOUNCEMENT_REASONS options and the passive-delivery hint when toggled on', () => {
		const { body } = render(AnnouncementOptions, {
			props: { value: '', disabled: false, invalid: true }
		});
		expect(body).toContain('Select a reason');
		expect(body).toContain('required');
		expect(body).toContain('aria-invalid="true"');
		expect(body).toContain(
			"Delivers passively to channel members' inboxes without waking idle agents unless @mentioned."
		);
		for (const reason of ANNOUNCEMENT_REASONS) {
			expect(body).toContain(`value="${reason}"`);
			expect(body).toContain(REASON_LABEL[reason]);
		}
	});

	it('requires a reason when announcement mode is enabled and validates normal messages', () => {
		expect(
			composerValidationError({
				announcement: '',
				hasPendingUploads: false,
				hasFailedUploads: false,
				body: 'Heads up',
				readyAttachmentCount: 0
			})
		).toEqual({ error: 'Choose a reason for your announcement.' });

		expect(
			composerValidationError({
				announcement: 'ready_for_review',
				hasPendingUploads: false,
				hasFailedUploads: false,
				body: 'Heads up',
				readyAttachmentCount: 0
			})
		).toEqual({});
	});

	it('decodes only known DeliveredBecause wire values', () => {
		for (const value of [
			'addressed',
			'thread_reply',
			'mention',
			'announcement',
			'answer_candidate'
		] as const) {
			expect(decodeDeliveredBecause(value)).toBe(value);
		}
		expect(decodeDeliveredBecause('direct')).toBeUndefined();
		expect(decodeDeliveredBecause('unknown')).toBeUndefined();
		expect(decodeDeliveredBecause('')).toBeUndefined();
		expect(decodeDeliveredBecause(null)).toBeUndefined();
		expect(decodeDeliveredBecause(42)).toBeUndefined();
	});
});
