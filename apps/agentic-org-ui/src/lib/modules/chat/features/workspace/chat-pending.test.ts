import { describe, expect, it, vi } from 'vitest';
import type { ChatApi } from '../../api';
import type { PendingMessage } from '../../types';
import { settlePending } from './chat-snapshot';
import { pendingToMessage } from '../../helpers';
import { deliverPendingMessage } from './chat-workspace-helpers';

const row = (over: Partial<PendingMessage> = {}): PendingMessage => ({
	key: 1,
	change_id: 'cmd-1',
	conversation_id: 'c1',
	body: 'hello',
	created_at: '2026-12-04T10:00:00Z',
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

	it('reconciles an accepted send immediately while the background reload is still pending', async () => {
		const p = row();
		const reload = vi.fn(() => new Promise<'ok'>(() => {}));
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
		expect(p.status).toBe('delivered');
		expect(pendingToMessage(p, 'author')).toMatchObject({ id: 'cmd-1', created_at: p.created_at });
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
			reload: async () => 'ok' as const,
			listEl: () => undefined
		});
		expect(p.status).toBe('failed');
		expect(settlePending([p], [{ id: 'other' }])).toEqual([p]);
	});

	it('checks a lost ACK once and confirms delivery without a retry', async () => {
		const p = row();
		const chatApi = {
			command: vi.fn(async () => {
				throw { source: 'api', code: 'unavailable', message: 'offline' };
			}),
			status: vi.fn(async () => ({ state: 'applied', accepted: { id: 'srv-1' } }))
		} as unknown as ChatApi;
		const reload = vi.fn(async () => 'failed' as const);
		await deliverPendingMessage({
			chatApi,
			organizationId: 'org',
			p,
			retry: false,
			focusPlace: () => '',
			reload,
			listEl: () => undefined
		});
		expect(chatApi.status).toHaveBeenCalledOnce();
		expect(p.status).toBe('delivered');
		expect(p.delivered_id).toBe('srv-1');
	});

	it('checks an unavailable send once and reuses the exact command ID on retry', async () => {
		const p = row();
		const command = vi
			.fn()
			.mockRejectedValueOnce({ source: 'api', code: 'unavailable', message: 'offline' })
			.mockResolvedValueOnce({ id: p.change_id, conversation_id: 'c1' });
		const status = vi.fn(async () => ({ state: 'not_found' }));
		const chatApi = {
			command,
			status
		} as unknown as ChatApi;
		const input = {
			chatApi,
			organizationId: 'org',
			p,
			retry: false,
			focusPlace: () => '',
			reload: async () => 'ok' as const,
			listEl: () => undefined
		};
		await deliverPendingMessage(input);
		expect(p.status).toBe('failed');
		expect(status).toHaveBeenCalledExactlyOnceWith('org', p.change_id);
		await deliverPendingMessage(input);
		expect(p.status).toBe('delivered');
		expect(command.mock.calls.map((call) => call[1].change_id)).toEqual([p.change_id, p.change_id]);
		expect(status).toHaveBeenCalledOnce();
	});
});
