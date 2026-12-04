import { describe, expect, it, vi } from 'vitest';
import { ConversationAccessFence } from '$lib/modules/messaging/conversation-access-fence';
import { ConversationAccess } from './conversation-access';

describe('ConversationAccess', () => {
	it.each([false, true])(
		'requires confirmed history to restore revoked access (whole inventory: %s)',
		(whole) => {
			const access = new ConversationAccess();
			const listed = ['revoked', 'retained', 'unselected'];
			const reconcile = (confirmedHistoryConversationIds: string[]) =>
				access.reconcileFeed(
					access.begin('org-a'),
					true,
					{ rows: [], more: 0, authorizedConversationIds: listed, confirmedHistoryConversationIds },
					[]
				);

			reconcile(['revoked', 'retained']);
			expect(access.allows('unselected')).toBe(true);
			access.deny(whole ? undefined : 'revoked');
			reconcile(['retained']);
			expect(access.allows('retained')).toBe(true);
			expect(access.allows('unselected')).toBe(!whole);
			expect(access.allows('revoked')).toBe(false);
			reconcile(listed);
			expect(access.allows('revoked')).toBe(true);
			reconcile([]);
			expect(access.allows('revoked')).toBe(true);
		}
	);

	it('delegates supersession, denial blocking, and confirmed-history restore to the shared ConversationAccessFence', () => {
		const observeSpy = vi.spyOn(ConversationAccessFence.prototype, 'observeListing');
		const denySpy = vi.spyOn(ConversationAccessFence.prototype, 'denyConversation');
		const reconcileSpy = vi.spyOn(ConversationAccessFence.prototype, 'reconcileAuthorized');

		try {
			const access = new ConversationAccess();
			const ticket = access.begin('org-a');
			access.observeFeed(ticket, { inventory: ['c-1'] }, []);
			access.reconcileFeed(
				ticket,
				true,
				{
					rows: [],
					more: 0,
					authorizedConversationIds: ['c-1'],
					confirmedHistoryConversationIds: ['c-1']
				},
				[]
			);
			access.deny('c-1');

			expect(observeSpy).toHaveBeenCalledTimes(1);
			expect(reconcileSpy).toHaveBeenCalledTimes(1);
			expect(denySpy).toHaveBeenCalledExactlyOnceWith('c-1');
		} finally {
			observeSpy.mockRestore();
			denySpy.mockRestore();
			reconcileSpy.mockRestore();
		}
	});
});
