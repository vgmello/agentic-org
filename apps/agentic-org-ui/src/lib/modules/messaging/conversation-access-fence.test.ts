import { describe, expect, it } from 'vitest';
import { ConversationAccessFence } from './conversation-access-fence';

describe('ConversationAccessFence', () => {
	it('supersedes older listings and fences cold conversations omitted by a newer listing', () => {
		const fence = new ConversationAccessFence();
		const oldRead = fence.beginRead();
		const newerRead = fence.beginRead();

		const newerObserved = fence.observeListing(newerRead, ['kept']);
		expect(newerObserved).toEqual({
			stale: false,
			superseded: false,
			omitted: [],
			newlyConfirmed: [],
			fenced: []
		});

		const oldObserved = fence.observeListing(oldRead, ['cold', 'kept']);
		expect(oldObserved.superseded).toBe(true);
		expect(oldObserved.fenced).toEqual(['cold']);
		expect(fence.isSuperseded(oldRead)).toBe(true);
		expect(fence.isConversationFresh(oldRead.seq, 'cold')).toBe(false);
		expect(fence.isConversationFresh(newerRead.seq, 'cold')).toBe(false);

		const laterRead = fence.beginRead();
		expect(fence.isConversationFresh(laterRead.seq, 'cold')).toBe(true);
	});

	it('requires confirmed history to restore a withdrawn conversation (single or whole inventory)', () => {
		for (const wholeInventory of [false, true]) {
			const fence = new ConversationAccessFence();
			const listed = ['revoked', 'retained', 'unselected'];

			const r1 = fence.beginRead();
			fence.reconcileAuthorized(r1, listed, ['revoked', 'retained']);
			expect(fence.allows('unselected')).toBe(true);
			expect(fence.allows('revoked')).toBe(true);

			if (wholeInventory) fence.denyInventory();
			else fence.denyConversation('revoked');

			expect(fence.allows('revoked')).toBe(false);
			expect(fence.allows('retained')).toBe(!wholeInventory);

			// Listing re-includes revoked, but only retained has confirmed history.
			const r2 = fence.beginRead();
			const res2 = fence.reconcileAuthorized(r2, listed, ['retained']);
			expect(res2.applied).toBe(true);
			expect(fence.allows('retained')).toBe(true);
			expect(fence.allows('unselected')).toBe(!wholeInventory);
			expect(fence.allows('revoked')).toBe(false);
			expect(res2.withdrawn).toContain('revoked');

			// Confirmed history restores access and clears withdrawal confirmation.
			const r3 = fence.beginRead();
			const res3 = fence.reconcileAuthorized(r3, listed, listed);
			expect(res3.restored).toContain('revoked');
			expect(fence.allows('revoked')).toBe(true);

			// Once restored, empty confirmed history no longer blocks an allowed conversation.
			const r4 = fence.beginRead();
			fence.reconcileAuthorized(r4, listed, []);
			expect(fence.allows('revoked')).toBe(true);
		}
	});

	it('keeps a denial fence for an overlapping reader even after a superseded read restarts', () => {
		const fence = new ConversationAccessFence();
		const readerA = fence.beginRead();
		const readerB = fence.beginRead();

		fence.observeListing(readerA, ['x', 'y']);
		fence.observeListing(readerB, ['x', 'y']);
		expect(fence.isSuperseded(readerA)).toBe(true);

		// Reader A observes 403 for x; fence blocks all reads <= current sequence (including B).
		const denied = fence.denyConversation('x');
		expect(denied.newlyConfirmed).toBe(true);

		// Reader A restarts adopting B's listing sequence so it does not supersede B.
		const restartA = fence.beginRead(fence.currentListingSeq());
		expect(restartA.listingSeq).toBe(readerB.listingSeq);
		expect(restartA.seq).toBeGreaterThan(readerB.seq);

		// Restart listing does not lift the fence for B.
		const restartObs = fence.observeListing(restartA, ['x', 'y']);
		expect(restartObs.superseded).toBe(false);
		expect(restartObs.fenced).toEqual([]);
		expect(fence.fencedForRead(readerB, ['x', 'y'])).toEqual(['x']);
	});

	it('deduplicates confirmed withdrawal notifications until history restores access', () => {
		const fence = new ConversationAccessFence();
		const r1 = fence.beginRead();
		fence.reconcileAuthorized(r1, ['c1'], ['c1']);

		expect(fence.denyConversation('c1').newlyConfirmed).toBe(true);
		expect(fence.denyConversation('c1').newlyConfirmed).toBe(false);

		const r2 = fence.beginRead();
		fence.reconcileAuthorized(r2, ['c1'], ['c1']);
		expect(fence.denyConversation('c1').newlyConfirmed).toBe(true);
	});

	it('invalidates prior read tickets cleanly on reset()', () => {
		const fence = new ConversationAccessFence();
		const before = fence.beginRead();
		fence.reconcileAuthorized(before, ['c1'], ['c1']);
		expect(fence.allows('c1')).toBe(true);

		fence.reset();
		expect(fence.isInScope(before.seq)).toBe(false);
		expect(fence.isFresh(before.seq)).toBe(false);
		expect(fence.allows('c1')).toBe(false);

		const after = fence.beginRead();
		expect(fence.isInScope(after.seq)).toBe(true);
		expect(fence.isFresh(after.seq)).toBe(true);
	});
});
