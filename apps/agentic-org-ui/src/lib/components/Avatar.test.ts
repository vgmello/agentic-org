import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import Avatar from './Avatar.svelte';
import MessagingAvatar from '$lib/modules/messaging/components/Avatar.svelte';

describe('Avatar remote PC monitor badge', () => {
	it('fails closed when remote is omitted', () => {
		const { body } = render(Avatar, { props: { name: 'Ada Lovelace', size: 'md' } });
		expect(body).toContain('AL');
		expect(body).not.toContain('avatar-remote-badge');
		expect(body).not.toContain('data-remote-lease');
	});

	it('renders neutral bottom-left monitor badge for active external lease', () => {
		const { body } = render(Avatar, {
			props: { name: 'Ada Lovelace', size: 'sm', remote: 'active' }
		});
		expect(body).toContain('data-testid="avatar-remote-badge"');
		expect(body).toContain('data-remote-lease="active"');
		expect(body).toContain('size-sm');
		expect(body).not.toContain('is-warn');
	});

	it.each(['expiring', 'expired'] as const)(
		'applies amber warning tint class for %s lease',
		(lease) => {
			const { body } = render(Avatar, {
				props: { name: 'Ada Lovelace', size: 'lg', remote: lease }
			});
			expect(body).toContain('data-testid="avatar-remote-badge"');
			expect(body).toContain(`data-remote-lease="${lease}"`);
			expect(body).toContain('size-lg');
			expect(body).toContain('is-warn');
		}
	);
});

describe('Messaging Avatar remote PC monitor badge', () => {
	it('renders both bottom-right presence dot and bottom-left remote badge without conflict', () => {
		const { body } = render(MessagingAvatar, {
			props: {
				name: 'Ada Lovelace',
				kind: 'agent',
				presence: 'working',
				remote: 'expiring',
				size: 'sm'
			}
		});
		expect(body).toContain('data-testid="presence-dot"');
		expect(body).toContain('data-presence="working"');
		expect(body).toContain('data-testid="avatar-remote-badge"');
		expect(body).toContain('data-remote-lease="expiring"');
		expect(body).toContain('is-warn');
	});

	it('omits remote badge when remote is absent', () => {
		const { body } = render(MessagingAvatar, {
			props: { name: 'Ada Lovelace', kind: 'agent', presence: 'available', size: 'md' }
		});
		expect(body).toContain('data-testid="presence-dot"');
		expect(body).not.toContain('avatar-remote-badge');
	});
});
