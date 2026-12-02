import { expect, it } from 'vitest';
import { createHttpInboxApi } from './http-api';
import {
	extractMessageId,
	isOpenMailboxReference,
	openMailboxCoverage,
	type OpenMailboxCoverage
} from './open-mailbox';

it('reads the message ID from an Inbox reference and recognizes only mailbox references', () => {
	expect(extractMessageId('office-1:msg:0193-abc')).toBe('0193-abc');
	expect(extractMessageId('office-1:run:r-1')).toBeUndefined();
	expect(extractMessageId('plain-id')).toBeUndefined();
	expect(extractMessageId('office-1:msg:')).toBeUndefined();
	expect(isOpenMailboxReference('office-1:msg:0193-abc')).toBe(true);
	expect(isOpenMailboxReference('office-1:run:r-1')).toBe(false);
});

it('carries Open mailbox evidence alongside the existing message-only Inbox link', async () => {
	const inbox = createHttpInboxApi({
		http: {
			read: async () => ({
				status: 200,
				body: {
					ok: true,
					result: {
						items: [
							{
								ref: 'hq:msg:m1',
								source: 'ask',
								summary: 'Ask',
								state: 'open',
								actions: [{ type: 'open', open: { target: 'message', id: 'm1' } }]
							}
						],
						degraded: []
					}
				}
			}),
			submit: async () => ({ status: 404, body: {} })
		}
	});
	let coverage: OpenMailboxCoverage | undefined;
	const items = await inbox.list('org-a', undefined, (result) => (coverage = result));
	expect(items[0]).toMatchObject({ id: 'hq:msg:m1', open: { path: '/chat?m=m1' } });
	expect(coverage).toEqual({ references: ['hq:msg:m1'] });
});

it('uses the covered cutoff and rejects unavailable, truncated-source or malformed evidence', () => {
	const mailbox = { ref: 'hq:msg:m1', summary: 'Ask', created_at_ms: 5 };
	const page = { items: [mailbox], next_cursor: 'opaque', counts: { total: 51 }, degraded: [] };
	expect(openMailboxCoverage(page)).toEqual({ references: ['hq:msg:m1'], coveredAfterMs: 5 });
	expect(openMailboxCoverage({ ...page, items: [{}] })).toBeUndefined();
	expect(openMailboxCoverage({ ...page, degraded: ['mailbox'] })).toBeUndefined();
	expect(openMailboxCoverage({ ...page, counts: { total: 52 } })).toBeUndefined();
	expect(
		openMailboxCoverage({
			...page,
			items: [{ ref: 'work:review:1', summary: 'Review' }, mailbox],
			counts: { total: 52 }
		})
	).toEqual({ references: ['work:review:1', 'hq:msg:m1'], coveredAfterMs: 5 });
});
