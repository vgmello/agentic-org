/**
 * Pure conversation-access revocation fence shared by Chat (`messaging/http-api.ts`) and
 * Activity (`activity/features/command-center/conversation-access.ts`).
 *
 * Enforces the three shared security invariants:
 * 1. A newer authoritative conversation listing supersedes older listings and fences cold omissions.
 * 2. Any explicit denial (single-conversation or whole-inventory 403/404) fences all in-flight reads
 *    started at or before the denial.
 * 3. Once a conversation's withdrawal is confirmed, a later listing alone cannot restore access;
 *    only confirmed authorized history restores it.
 */
export interface ConversationReadTicket {
	/** Monotonic sequence assigned when this read began. */
	readonly seq: number;
	/** Listing sequence represented by this read (adopted on restarted reads so restarts never cascade). */
	readonly listingSeq: number;
}

export interface ObserveListingResult {
	/** True when this read was already fenced by a whole-inventory denial. */
	stale: boolean;
	/** True when a newer authoritative listing already superseded `ticket.listingSeq`. */
	superseded: boolean;
	/** Previously listed/allowed/known IDs absent from this newer listing. */
	omitted: string[];
	/** Subset of `omitted` whose withdrawal was newly confirmed (dedupes subscriber broadcasts). */
	newlyConfirmed: string[];
	/** Candidate IDs fenced by an active per-conversation denial at or after `ticket.seq`. */
	fenced: string[];
}

export interface ReconcileAuthorizedResult {
	/** True when the ticket was applied (fresh and not superseded). */
	applied: boolean;
	/** Conversations authorized by this reconciliation. */
	allowed: string[];
	/** Previously allowed or confirmed-withdrawn conversations blocked by this reconciliation. */
	withdrawn: string[];
	/** Previously withdrawn conversations whose access was restored by confirmed history. */
	restored: string[];
	/** True when at least one conversation transitioned from disallowed to allowed. */
	added: boolean;
}

export class ConversationAccessFence {
	private sequence = 0;
	private scopeStartedAfter = 0;
	private listingSeq = 0;
	private reconciledSeq = 0;
	private listed = new Set<string>();
	private allowed = new Set<string>();
	private inventoryDeniedThrough = 0;
	private readonly deniedThrough = new Map<string, number>();
	private readonly confirmedWithdrawals = new Set<string>();

	/** Resets conversation state for a new scope while keeping the sequence monotonic. */
	reset(): void {
		this.scopeStartedAfter = this.sequence;
		this.inventoryDeniedThrough = this.sequence;
		this.listingSeq = 0;
		this.reconciledSeq = 0;
		this.listed.clear();
		this.allowed.clear();
		this.deniedThrough.clear();
		this.confirmedWithdrawals.clear();
	}

	/** Starts a new read; pass `adoptedListingSeq` when restarting a superseded read. */
	beginRead(adoptedListingSeq?: number): ConversationReadTicket {
		const seq = ++this.sequence;
		return { seq, listingSeq: adoptedListingSeq ?? seq };
	}

	/** True when `readSeq` began after the latest `reset()`. */
	isInScope(readSeq: number): boolean {
		return readSeq > this.scopeStartedAfter;
	}

	/** True when `readSeq` began after the latest whole-inventory denial or scope reset. */
	isFresh(readSeq: number): boolean {
		return readSeq > this.inventoryDeniedThrough;
	}

	/** True when `readSeq` began after the latest denial fence for `conversationId`. */
	isConversationFresh(readSeq: number, conversationId: string): boolean {
		return readSeq > (this.deniedThrough.get(conversationId) ?? 0);
	}

	/** True when `conversationId` is currently authorized (or undefined for non-conversation items). */
	allows(conversationId: string | undefined): boolean {
		return conversationId === undefined || this.allowed.has(conversationId);
	}

	/** Current set of authorized conversation IDs. */
	allowedIds(): ReadonlySet<string> {
		return this.allowed;
	}

	/** Latest authoritative listing sequence. */
	currentListingSeq(): number {
		return this.listingSeq;
	}

	/** Latest authoritative listed conversation IDs. */
	listedIds(): ReadonlySet<string> {
		return this.listed;
	}

	/** True when a newer authoritative listing has superseded `ticket.listingSeq`. */
	isSuperseded(ticket: ConversationReadTicket): boolean {
		return ticket.listingSeq < this.listingSeq;
	}

	/** Returns IDs from `knownIds` absent from the latest authoritative listing. */
	missingFromListing(knownIds: readonly string[]): string[] {
		return knownIds.filter((id) => !this.listed.has(id));
	}

	private bumpDenialFence(conversationId: string, watermark: number): void {
		const previous = this.deniedThrough.get(conversationId) ?? 0;
		if (watermark > previous) this.deniedThrough.set(conversationId, watermark);
	}

	private recordWithdrawal(conversationId: string, watermark: number): boolean {
		this.bumpDenialFence(conversationId, watermark);
		this.allowed.delete(conversationId);
		this.listed.delete(conversationId);
		const newlyConfirmed = !this.confirmedWithdrawals.has(conversationId);
		this.confirmedWithdrawals.add(conversationId);
		return newlyConfirmed;
	}

	/** Records an authoritative refusal (403/404) for a single conversation. */
	denyConversation(conversationId: string): { newlyConfirmed: boolean } {
		return { newlyConfirmed: this.recordWithdrawal(conversationId, this.sequence) };
	}

	/** Records an authoritative refusal (403/404) for the conversation inventory itself. */
	denyInventory(knownIds: readonly string[] = []): {
		withdrawn: string[];
		newlyConfirmed: string[];
	} {
		const withdrawn = [...new Set([...this.listed, ...this.allowed, ...knownIds])];
		this.listingSeq = ++this.sequence;
		this.reconciledSeq = 0;
		this.inventoryDeniedThrough = this.sequence;
		this.listed.clear();
		this.allowed.clear();
		const newlyConfirmed: string[] = [];
		for (const id of withdrawn) {
			if (this.recordWithdrawal(id, this.sequence)) newlyConfirmed.push(id);
		}
		return { withdrawn, newlyConfirmed };
	}

	/** Conversation IDs in `candidates` that remain in confirmedWithdrawals pending confirmed history. */
	pendingWithdrawals(candidates: Iterable<string>): string[] {
		const out: string[] = [];
		for (const id of candidates) {
			if (this.confirmedWithdrawals.has(id)) out.push(id);
		}
		return out;
	}

	/**
	 * Applies an observed conversation inventory listing for `ticket`.
	 * - Stale against a whole-inventory denial -> ignored (`stale: true`).
	 * - Older than `listingSeq` -> `superseded: true`, and fences any cold ID absent from `listed`.
	 * - Current -> updates `listingSeq`/`listed`, fences omitted prior IDs at `this.sequence`,
	 *   and returns any candidates fenced by a newer explicit denial.
	 */
	observeListing(
		ticket: ConversationReadTicket,
		inventory: readonly string[],
		knownIds: readonly string[] = []
	): ObserveListingResult {
		if (!this.isFresh(ticket.seq)) {
			return { stale: true, superseded: false, omitted: [], newlyConfirmed: [], fenced: [] };
		}
		if (ticket.listingSeq < this.listingSeq) {
			// An older read has not finished its histories yet; fence cold IDs absent from the newer listing.
			const fenced: string[] = [];
			for (const id of inventory) {
				if (this.listed.has(id) || !this.isConversationFresh(this.listingSeq, id)) continue;
				this.bumpDenialFence(id, this.listingSeq);
				this.confirmedWithdrawals.add(id);
				fenced.push(id);
			}
			return { stale: false, superseded: true, omitted: [], newlyConfirmed: [], fenced };
		}

		const priorIds = new Set([...this.listed, ...this.allowed, ...knownIds]);
		const nextListed = new Set(inventory);
		const candidateIds = new Set([...priorIds, ...nextListed]);

		if (ticket.listingSeq > this.listingSeq) this.reconciledSeq = 0;
		this.listingSeq = ticket.listingSeq;
		this.listed = nextListed;

		const fenced = this.fencedForRead(ticket, candidateIds);
		for (const id of fenced) this.listed.delete(id);

		const omitted: string[] = [];
		const newlyConfirmed: string[] = [];
		for (const id of priorIds) {
			if (this.listed.has(id)) continue;
			omitted.push(id);
			if (this.recordWithdrawal(id, this.sequence)) newlyConfirmed.push(id);
		}

		return { stale: false, superseded: false, omitted, newlyConfirmed, fenced };
	}

	/** Returns candidate IDs blocked for `ticket` by a per-conversation denial at or after `ticket.seq`. */
	fencedForRead(ticket: ConversationReadTicket, candidateIds: Iterable<string>): string[] {
		const blocked: string[] = [];
		for (const id of candidateIds) {
			if (!this.isConversationFresh(ticket.seq, id)) blocked.push(id);
		}
		return blocked;
	}

	/**
	 * Reconciles listed conversations with confirmed history reads.
	 * Any conversation in `confirmedWithdrawals` requires presence in `confirmedHistoryIds` to restore.
	 */
	reconcileAuthorized(
		ticket: ConversationReadTicket,
		listedIds: readonly string[],
		confirmedHistoryIds: readonly string[] = listedIds
	): ReconcileAuthorizedResult {
		if (!this.isFresh(ticket.seq) || ticket.listingSeq < this.listingSeq) {
			return { applied: false, allowed: [], withdrawn: [], restored: [], added: false };
		}

		const confirmed = new Set(confirmedHistoryIds);
		// An older overlapping read at the same listingSeq (e.g. a peer alongside a restarted reader)
		// filters its own snapshot without mutating or rolling back the newer reader's reconciled state.
		if (ticket.listingSeq === this.listingSeq && ticket.seq < this.reconciledSeq) {
			const withdrawn = listedIds.filter(
				(id) =>
					!this.isConversationFresh(ticket.seq, id) ||
					(this.confirmedWithdrawals.has(id) && !confirmed.has(id))
			);
			return { applied: false, allowed: [], withdrawn, restored: [], added: false };
		}

		const nextAllowed = new Set<string>();
		const withdrawn: string[] = [];
		const restored: string[] = [];

		for (const id of listedIds) {
			if (!this.isConversationFresh(ticket.seq, id)) {
				withdrawn.push(id);
				continue;
			}
			if (this.confirmedWithdrawals.has(id) && !confirmed.has(id)) {
				withdrawn.push(id);
				continue;
			}
			nextAllowed.add(id);
			if (this.confirmedWithdrawals.has(id) && confirmed.has(id)) {
				this.confirmedWithdrawals.delete(id);
				restored.push(id);
			}
		}

		const added = [...nextAllowed].some((id) => !this.allowed.has(id));
		for (const id of [...this.allowed]) {
			if (nextAllowed.has(id)) continue;
			this.recordWithdrawal(id, this.sequence);
			withdrawn.push(id);
		}
		for (const id of nextAllowed) this.allowed.add(id);

		const prevListingSeq = this.listingSeq;
		this.listingSeq = ticket.listingSeq;
		this.reconciledSeq =
			ticket.listingSeq > prevListingSeq ? ticket.seq : Math.max(this.reconciledSeq, ticket.seq);
		this.listed = new Set(nextAllowed);

		return {
			applied: true,
			allowed: [...nextAllowed],
			withdrawn: [...new Set(withdrawn)],
			restored,
			added
		};
	}
}
