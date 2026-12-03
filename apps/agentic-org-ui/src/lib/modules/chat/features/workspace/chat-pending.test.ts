import { describe, expect, it, vi } from 'vitest';
import type { ChatApi } from '../../api';
import type { PendingMessage } from '../../types';
import { settlePending } from './chat-snapshot';
import { deliverPendingMessage } from './chat-workspace-helpers';

const row = (over: Partial<PendingMessage> = {}): PendingMessage => ({
	key: 1,
	change_id: 'cmd-1',
	conversation_id: 'c1',
	body: 'hello',
	attachments: [],
	status: 'sending',
	...over
});

describe('pending message reconciliation', () => {
	it('keeps the row through a reload that does not hold the server copy yet', () => {
		const pending = [row()];
		expect(settlePending(pending, [{ id: 'other' }])).toBe(pending);
	});

	it('replaces the row once, when the server copy with the same command id arrives', () => {
		expect(settlePending([row(), row({ key: 2, change_id: 'cmd-2' })], [{ id: 'cmd-1' }])).toEqual([
			row({ key: 2, change_id: 'cmd-2' })
		]);
		expect(settlePending([row({ delivered_id: 'srv-9' })], [{ id: 'srv-9' }])).toEqual([]);
	});

	it('does not remove the row when the send is accepted; the reload decides', async () => {
		const p = row();
		const reload = vi.fn(async () => true);
		const chatApi = {
			command: vi.fn(async () => ({ id: 'cmd-1', conversation_id: 'c1' }))
		} as unknown as ChatApi;
		await deliverPendingMessage({
			chatApi,
			organizationId: 'org',
			p,
			retry: false,
			focusPlace: () => '',
			reload,
			listEl: () => undefined
		});
		expect(reload).toHaveBeenCalled();
		expect(p.delivered_id).toBe('cmd-1');
		// still shown until a snapshot holds it; the stale one does not drop it
		expect(settlePending([p], [])).toEqual([p]);
		expect(settlePending([p], [{ id: 'cmd-1' }])).toEqual([]);
	});

	it('keeps a failed row with its error so Retry can send it again', async () => {
		const p = row();
		const chatApi = {
			command: vi.fn(async () => {
				throw new Error('Rejected');
			})
		} as unknown as ChatApi;
		await deliverPendingMessage({
			chatApi,
			organizationId: 'org',
			p,
			retry: false,
			focusPlace: () => '',
			reload: async () => true,
			listEl: () => undefined
		});
		expect(p.status).toBe('failed');
		expect(settlePending([p], [{ id: 'other' }])).toEqual([p]);
	});

	it.each([
		['a superseded reload leaves the row sending', false, 'sending'],
		['a finished reload without the message marks it unconfirmed', true, 'unknown']
	] as const)('%s', async (_name, finished, status) => {
		const p = row();
		const chatApi = {
			command: vi.fn(async () => ({ id: 'cmd-1', conversation_id: 'c1' }))
		} as unknown as ChatApi;
		await deliverPendingMessage({
			chatApi,
			organizationId: 'org',
			p,
			retry: false,
			focusPlace: () => '',
			reload: async () => finished,
			listEl: () => undefined
		});
		expect(p.status).toBe(status);
	});
});
