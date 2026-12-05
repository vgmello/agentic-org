import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import type { ComponentProps } from 'svelte';
import MessageRow from './components/MessageRow.svelte';
import { ctxAs, NOW } from './testkit';

const ctx = ctxAs();
const message = {
	id: 'root',
	from: 'sam',
	conversation_id: 'c-general',
	kind: 'reply' as const,
	body: 'Plain message.',
	created_at: NOW
};
const base: ComponentProps<typeof MessageRow> = {
	message,
	ctx,
	now: NOW,
	rowData: { replies: [], mode: 'none' }
};
const html = (props: Partial<typeof base> = {}) =>
	render(MessageRow, { props: { ...base, ...props } }).body;

describe('MEM-2 cold row presentation', () => {
	for (const [inThread, withThread] of [
		[false, false],
		[true, true],
		[false, true]
	] as const) {
		it(`offers Reply only outside a thread with a handler (${inThread}/${withThread})`, () => {
			const output = html({
				inThread,
				active: true,
				onthread: withThread ? () => undefined : undefined
			});
			expect(output.includes('aria-label="Reply in thread"')).toBe(!inThread && withThread);
		});
	}
	it('renders optimistic sending rows cleanly without row actions or a Sending… footer', () => {
		const output = html({
			delivery: { status: 'sending' },
			active: true,
			onthread: () => undefined
		});
		expect(output).not.toContain('data-testid="message-menu"');
		expect(output).not.toContain('role="toolbar"');
		expect(output).not.toContain('Sending…');
		expect(output).not.toContain('data-testid="sending"');
	});
	it('renders failed rows dimmed with calm inline Retry and Dismiss without row actions', () => {
		const output = html({
			delivery: { status: 'failed', error: 'Retry later' },
			active: true,
			onthread: () => undefined
		});
		expect(output).not.toContain('data-testid="message-menu"');
		expect(output).not.toContain('role="toolbar"');
		expect(output).toContain("Couldn't deliver this message");
		expect(output).toContain('title="Retry later"');
		expect(output).toContain('Retry');
		expect(output).toContain('Dismiss');
		expect(output).toContain('opacity-60');
	});
	it('retains read-only rows without actions even when active', () => {
		const output = html({ readOnly: true, active: true });
		expect(output).not.toContain('data-testid="message-menu"');
		expect(output).not.toContain('role="toolbar"');
	});
	it('shows "replied to a thread" only for also_in_channel rows outside a thread', () => {
		expect(
			html({ message: { ...message, thread_root_id: 'parent', also_in_channel: true } })
		).toContain('replied to a thread');
		expect(
			html({
				message: { ...message, thread_root_id: 'parent', also_in_channel: true },
				inThread: true
			})
		).not.toContain('replied to a thread');
		expect(html({ message: { ...message, thread_root_id: 'parent' } })).not.toContain(
			'replied to a thread'
		);
	});
	const metadata: [string, Partial<typeof base>, string][] = [
		['kind', { message: { ...message, kind: 'announcement' } }, 'Announcement'],
		['bridge', { message: { ...message, bridge: 'slack' } }, 'data-testid="bridge-badge"'],
		['channel reply', { message: { ...message, also_in_channel: true } }, 'replied to a thread'],
		['pin', { message: { ...message, pinned: true } }, 'title="Pinned"'],
		['location', { where: '#elsewhere' }, 'in #elsewhere'],
		['mute', { rowData: { ...base.rowData, mode: 'muted' } }, '>muted</span>'],
		['digest', { rowData: { ...base.rowData, mode: 'digest' } }, '>digest</span>']
	];
	for (const [name, props, expected] of metadata) {
		it(`retains ${name} metadata when it is the only secondary field`, () => {
			expect(html(props)).toContain(expected);
			expect(html()).not.toContain(expected);
		});
	}
	const details: [string, Partial<typeof base>, string][] = [
		['attachment', { message: { ...message, attachments: ['design.txt'] } }, 'design.txt'],
		['reaction', { message: { ...message, reactions: { seen: ['owner'] } } }, 'aria-label="OK, 1"'],
		[
			'replies',
			{
				rowData: {
					...base.rowData,
					replies: [{ ...message, id: 'reply', thread_root_id: message.id }]
				},
				onthread: () => undefined
			},
			'data-testid="replies-link"'
		],
		['navigation', { onopen: () => undefined }, 'Open in conversation'],
		['checking', { delivery: { status: 'checking' } }, 'Checking status…'],
		[
			'failure',
			{ delivery: { status: 'failed', error: 'Retry later' } },
			"Couldn't deliver this message"
		]
	];
	for (const [name, props, expected] of details) {
		it(`retains ${name} when it is the only detail under the body`, () => {
			expect(html(props)).toContain(expected);
			expect(html()).not.toContain(expected);
		});
	}
});
