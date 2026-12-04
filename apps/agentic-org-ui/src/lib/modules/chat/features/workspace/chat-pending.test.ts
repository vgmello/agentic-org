import { describe, expect, it, vi } from 'vitest';
import type { ChatApi } from '../../api';
import type { ChatSnapshot, PendingMessage } from '../../types';
import { reconcileAcceptedMessage, settlePending } from './chat-snapshot';
import { checkPendingMessageStatus, deliverPendingMessage } from './chat-workspace-helpers';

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
		const reload = vi.fn(async () => 'ok' as const);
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
			reload: async () => 'ok' as const,
			listEl: () => undefined
		});
		expect(p.status).toBe('failed');
		expect(settlePending([p], [{ id: 'other' }])).toEqual([p]);
	});

	it.each([
		[
			'an accepted send with a superseded reload is delivered, not stuck sending',
			'superseded',
			'delivered'
		],
		['a finished reload without the message marks it unconfirmed', 'ok', 'unknown'],
		['an accepted send with a failed reload is delivered', 'failed', 'delivered']
	] as const)('%s', async (_name, result, status) => {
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
			reload: async () => result,
			listEl: () => undefined
		});
		expect(p.status).toBe(status);
	});

	it('reconciles silently in place on ACK without waiting for reload to finish', async () => {
		const p = row({
			change_id: '01950000-0000-7000-8000-000000000001',
			created_at: '2026-12-04T10:00:00.000Z'
		});
		let resolveReload!: (value: 'ok') => void;
		const reload = vi.fn(
			() =>
				new Promise<'ok'>((resolve) => {
					resolveReload = resolve;
				})
		);
		const snap: ChatSnapshot = {
			sample: false,
			office_running: true,
			state: {
				seq: 1,
				conversations: [],
				messages: [],
				read_at: {},
				mutes: [],
				typing: [],
				presence: {},
				applied: {}
			}
		};
		let current = snap;
		let pendingList = [p];
		const chatApi = {
			command: vi.fn(async () => ({ id: p.change_id, conversation_id: 'c1' }))
		} as unknown as ChatApi;

		await deliverPendingMessage({
			chatApi,
			organizationId: 'org',
			p,
			retry: false,
			focusPlace: () => '',
			reconcileAccepted: (item, accepted) => {
				current = reconcileAcceptedMessage(
					current,
					item,
					accepted,
					'owner',
					'2026-12-04T10:00:01.000Z'
				);
				pendingList = settlePending(pendingList, current.state.messages);
				return true;
			},
			reload,
			listEl: () => undefined
		});

		// Settled immediately before reload resolved
		expect(p.status).toBe('delivered');
		expect(p.delivered_id).toBe(p.change_id);
		expect(pendingList).toEqual([]);
		expect(current.state.messages).toHaveLength(1);
		expect(current.state.messages[0]).toMatchObject({
			id: p.change_id,
			conversation_id: 'c1',
			from: 'owner',
			body: 'hello',
			created_at: '2026-12-04T10:00:00.000Z'
		});
		expect(current.state.read_at['c1']).toBe('2026-12-04T10:00:00.000Z');
		// Reconciling the same id again is idempotent
		expect(
			reconcileAcceptedMessage(
				current,
				p,
				{ id: p.change_id, conversation_id: 'c1' },
				'owner',
				'2026-12-04T10:00:02.000Z'
			)
		).toBe(current);
		expect(reload).toHaveBeenCalledTimes(1);
		resolveReload('ok');
	});

	it('auto-checks once on unavailable: applied reconciles silently in place', async () => {
		const p = row();
		const reconcileAccepted = vi.fn(() => true);
		const reload = vi.fn(async () => 'ok' as const);
		const chatApi = {
			command: vi.fn(async () => {
				throw { source: 'api', code: 'unavailable', message: 'offline' };
			}),
			status: vi.fn(async () => ({
				state: 'applied',
				accepted: { id: 'srv-applied', conversation_id: 'c1' }
			}))
		} as unknown as ChatApi;
		await deliverPendingMessage({
			chatApi,
			organizationId: 'org',
			p,
			retry: false,
			focusPlace: () => '',
			reconcileAccepted,
			reload,
			listEl: () => undefined
		});
		expect(chatApi.status).toHaveBeenCalledWith('org', 'cmd-1');
		expect(reconcileAccepted).toHaveBeenCalledWith(p, { id: 'srv-applied', conversation_id: 'c1' });
		expect(p.status).toBe('delivered');
		expect(p.delivered_id).toBe('srv-applied');
	});

	it('auto-checks once on unavailable: not_found transitions straight to failed so Retry reuses change_id', async () => {
		const p = row();
		const chatApi = {
			command: vi
				.fn()
				.mockRejectedValueOnce({ source: 'api', code: 'unavailable', message: 'offline' })
				.mockResolvedValueOnce({ id: 'cmd-1', conversation_id: 'c1' }),
			status: vi.fn(async () => ({ state: 'not_found' }))
		} as unknown as ChatApi;
		await deliverPendingMessage({
			chatApi,
			organizationId: 'org',
			p,
			retry: false,
			focusPlace: () => '',
			reconcileAccepted: () => true,
			reload: async () => 'ok' as const,
			listEl: () => undefined
		});
		expect(p.status).toBe('failed');
		expect(p.delivered_id).toBeUndefined();

		await deliverPendingMessage({
			chatApi,
			organizationId: 'org',
			p,
			retry: true,
			focusPlace: () => '',
			reconcileAccepted: () => true,
			reload: async () => 'ok' as const,
			listEl: () => undefined
		});
		expect(p.status).toBe('delivered');
		expect(chatApi.command).toHaveBeenNthCalledWith(
			1,
			'org',
			expect.objectContaining({ change_id: 'cmd-1' })
		);
		expect(chatApi.command).toHaveBeenNthCalledWith(
			2,
			'org',
			expect.objectContaining({ change_id: 'cmd-1' })
		);
	});

	it('surfaces unknown only when both msg.send and the auto status check fail', async () => {
		const p = row();
		const chatApi = {
			command: vi.fn(async () => {
				throw { source: 'api', code: 'unavailable', message: 'offline' };
			}),
			status: vi.fn(async () => {
				throw { source: 'api', code: 'unavailable', message: 'still offline' };
			})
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
		expect(chatApi.status).toHaveBeenCalledWith('org', 'cmd-1');
		expect(p.status).toBe('unknown');
		expect(p.delivered_id).toBeUndefined();
	});

	it.each([
		['superseded', 'delivered'],
		['ok', 'unknown'],
		['failed', 'delivered']
	] as const)('after status says applied, a %s reload leaves %s', async (result, status) => {
		const p = row();
		const chatApi = {
			status: vi.fn(async () => ({ state: 'applied', accepted: { id: 'srv-1' } }))
		} as unknown as ChatApi;
		await checkPendingMessageStatus({
			chatApi,
			organizationId: 'org',
			p,
			reload: async () => result
		});
		expect(p.status).toBe(status);
	});
});
