import { SvelteSet } from 'svelte/reactivity';
import type { InboxItem } from '$lib/modules/inbox';
import {
	ConversationAccessFence,
	type ConversationReadTicket
} from '$lib/modules/messaging/conversation-access-fence';
import { inboxConversationId, rowConversationId } from '../../conversation-identity';
import type { ActivityChatAccess, ActivityFeedResult, ActivityRow } from '../../types';
import type { InboxConversationGate } from './inbox-coverage';

/**
 * Reactive Activity adapter over the shared `ConversationAccessFence` owned by `messaging`.
 * Owns only organization scoping and Svelte reactivity; all revocation rules live in the shared fence.
 */
export class ConversationAccess {
	private organizationId: string | undefined;
	private readonly fence = new ConversationAccessFence();
	private readonly allowed = new SvelteSet<string>();

	private syncAllowed(): void {
		const current = this.fence.allowedIds();
		for (const id of [...this.allowed]) {
			if (!current.has(id)) this.allowed.delete(id);
		}
		for (const id of current) {
			if (!this.allowed.has(id)) this.allowed.add(id);
		}
	}

	begin(organizationId: string): ConversationReadTicket {
		if (organizationId !== this.organizationId) {
			this.organizationId = organizationId;
			this.fence.reset();
			this.allowed.clear();
		}
		return this.fence.beginRead();
	}

	allows(id: string | undefined): boolean {
		return id === undefined || this.allowed.has(id);
	}

	isInScope(ticket: ConversationReadTicket): boolean {
		return this.fence.isInScope(ticket.seq);
	}

	deny(conversationId?: string): void {
		if (conversationId !== undefined) this.fence.denyConversation(conversationId);
		else this.fence.denyInventory();
		this.syncAllowed();
	}

	observeFeed(
		ticket: ConversationReadTicket,
		observation: ActivityChatAccess,
		reportedDenials: (string | undefined)[]
	): boolean {
		if ('denied' in observation) {
			if (reportedDenials.includes(observation.denied)) return false;
			reportedDenials.push(observation.denied);
			this.deny(observation.denied);
			return true;
		}
		const observed = this.fence.observeListing(ticket, observation.inventory);
		this.syncAllowed();
		return !observed.stale && !observed.superseded && observed.omitted.length > 0;
	}

	reconcileFeed(
		ticket: ConversationReadTicket,
		current: boolean,
		result: ActivityFeedResult,
		reportedDenials: readonly (string | undefined)[]
	) {
		const { authorizedConversationIds: ids } = result;
		const inventoryDenied = result.inventoryDenied && !reportedDenials.includes(undefined);
		if (inventoryDenied) this.deny();
		const fresh = current && this.fence.isFresh(ticket.seq);
		let granted = false;
		if (ids && fresh) {
			const reconciled = this.fence.reconcileAuthorized(
				ticket,
				ids,
				result.confirmedHistoryConversationIds
			);
			this.syncAllowed();
			granted = reconciled.applied && reconciled.added;
		}
		// A later read may have restored access after earlier denials were already applied.
		const denied =
			result.deniedConversationIds?.filter((id) => !reportedDenials.includes(id)) ?? [];
		for (const id of denied) this.deny(id);
		return {
			granted,
			prune: Boolean(inventoryDenied || denied.length > 0 || (ids && fresh)),
			visible: fresh ? ids : undefined
		};
	}

	keepsRow(row: ActivityRow): boolean {
		return this.allows(rowConversationId(row));
	}

	keepsInboxItem(item: InboxItem): boolean {
		return this.allows(inboxConversationId(item));
	}

	filterFeedRows(
		ticket: ConversationReadTicket,
		rows: ActivityRow[],
		visible?: readonly string[]
	): ActivityRow[] {
		const ids = visible && new Set(visible);
		return rows.filter((row) => {
			const conversationId = rowConversationId(row);
			return (
				!conversationId ||
				(ids?.has(conversationId) &&
					this.fence.isConversationFresh(ticket.seq, conversationId) &&
					this.allows(conversationId))
			);
		});
	}

	inboxGate(ticket: ConversationReadTicket): InboxConversationGate {
		return {
			shouldCarry: (item) => {
				const conversationId = inboxConversationId(item);
				return (
					conversationId !== undefined &&
					(!this.fence.isFresh(ticket.seq) ||
						!this.fence.isConversationFresh(ticket.seq, conversationId))
				);
			},
			allows: (item) => this.allows(inboxConversationId(item))
		};
	}
}
