import {
	OpenInboxFence,
	type InboxItem,
	type OpenMailboxCoverage,
	type SnoozedChatCoverage
} from '$lib/modules/inbox';
import { openMailboxRecord } from '../../conversation-identity';
import type { ActivityRow } from '../../types';

export interface InboxPruning {
	openInbox: boolean;
	mailbox: boolean;
	snoozedChat: boolean;
}

export interface InboxConversationGate {
	/** True when an Inbox item's conversation should be carried forward rather than replaced by this read. */
	shouldCarry(item: InboxItem): boolean;
	/** True when an Inbox item's conversation is currently authorized. */
	allows(item: InboxItem): boolean;
}

/**
 * Owns Activity's three Inbox coverage filters (Open Inbox denial fence, Open Mailbox window, and
 * Snoozed Chat completeness) independently from the shared conversation-access fence.
 */
export class ActivityInboxCoverage {
	private organizationId: string | undefined;
	private sequence = 0;
	private scopeStartedAfter = 0;
	private latestMailbox = 0;
	private readonly openInboxFence = new OpenInboxFence();
	private mailboxReferences = new Set<string>();
	private mailboxCoveredAfterMs: number | undefined;
	private latestSnoozed = 0;
	private latestSnoozedObservation = 0;
	private snoozedMessageIds = new Set<string>();

	/** Starts a monotonic Inbox coverage read for `organizationId`, resetting state on org switch. */
	begin(organizationId: string): number {
		if (organizationId !== this.organizationId) {
			this.organizationId = organizationId;
			this.latestMailbox = 0;
			this.openInboxFence.fence(this.sequence);
			this.mailboxReferences.clear();
			this.mailboxCoveredAfterMs = undefined;
			this.latestSnoozed = 0;
			this.latestSnoozedObservation = 0;
			this.snoozedMessageIds.clear();
			this.scopeStartedAfter = this.sequence;
		}
		return ++this.sequence;
	}

	isInScope(read: number): boolean {
		return read > this.scopeStartedAfter;
	}

	reconcile(
		read: number,
		openMailbox?: OpenMailboxCoverage,
		snoozedChat?: SnoozedChatCoverage
	): InboxPruning | undefined {
		const mailbox = this.reconcileMailbox(read, openMailbox);
		const openInbox = openMailbox?.denied === true;
		if (openInbox) this.openInboxFence.fence(this.sequence);
		if (snoozedChat?.messageIds.length) {
			// The adapter sees these IDs before Activity filters and caps displayed rows.
			this.latestSnoozedObservation = Math.max(read, this.latestSnoozedObservation);
		}
		const snoozed =
			snoozedChat?.complete === true &&
			read > this.latestSnoozed &&
			read >= this.latestSnoozedObservation;
		if (snoozed) {
			this.latestSnoozed = read;
			this.snoozedMessageIds = new Set(snoozedChat.messageIds);
		}
		return mailbox || snoozed ? { openInbox, mailbox, snoozedChat: snoozed } : undefined;
	}

	private reconcileMailbox(read: number, coverage?: OpenMailboxCoverage): boolean {
		if (!coverage || (!coverage.denied && read <= this.latestMailbox)) return false;
		// A receipt of denial fences every read that has already started in this scope.
		this.latestMailbox = coverage.denied ? ++this.sequence : read;
		this.mailboxReferences = new Set(coverage.references);
		this.mailboxCoveredAfterMs = coverage.coveredAfterMs;
		return true;
	}

	private mailboxLists(record: ActivityRow['openMailbox']): boolean {
		if (!record || this.mailboxReferences.has(record.reference)) return true;
		const boundary = this.mailboxCoveredAfterMs;
		return (
			boundary !== undefined && !(record.createdAtMs !== undefined && record.createdAtMs > boundary)
		);
	}

	private snoozedLists(messageId: string | undefined): boolean {
		return messageId === undefined || this.snoozedMessageIds.has(messageId);
	}

	private acceptsSnoozed(read: number, messageId: string | undefined): boolean {
		return (
			messageId === undefined ||
			read > this.latestSnoozed ||
			(read === this.latestSnoozed && this.snoozedLists(messageId))
		);
	}

	private observeSnoozed(read: number, items: readonly { snoozedChatMessageId?: string }[]): void {
		// A partial page can prove presence. An older complete read cannot erase it.
		if (read > this.latestSnoozedObservation && items.some((item) => item.snoozedChatMessageId)) {
			this.latestSnoozedObservation = read;
		}
	}

	keepsRow(row: ActivityRow, pruning?: InboxPruning): boolean {
		return (
			(!pruning?.openInbox || !row.fromOpenInbox) &&
			(!pruning?.mailbox || this.mailboxLists(row.openMailbox)) &&
			(!pruning?.snoozedChat || this.snoozedLists(row.snoozedChatMessageId))
		);
	}

	keepsInboxItem(item: InboxItem, pruning?: InboxPruning): boolean {
		return (
			(!pruning?.openInbox || !item.fromOpenInbox) &&
			(!pruning?.mailbox || this.mailboxLists(openMailboxRecord(item))) &&
			(!pruning?.snoozedChat || this.snoozedLists(item.snoozedChatMessageId))
		);
	}

	/** Filters incoming Activity rows against Inbox coverage fences and updates snoozed observation. */
	filterFeedRows(read: number, rows: ActivityRow[]): ActivityRow[] {
		const admitted = rows.filter(
			(row) =>
				this.openInboxFence.admits(read, row) &&
				(!row.openMailbox || read >= this.latestMailbox) &&
				this.acceptsSnoozed(read, row.snoozedChatMessageId)
		);
		this.observeSnoozed(read, admitted);
		return admitted;
	}

	/** Merges direct Inbox items against open-inbox, open-mailbox, and snoozed-chat coverage. */
	mergeInbox(
		read: number,
		items: InboxItem[],
		current: InboxItem[] = [],
		conversationGate?: InboxConversationGate
	): InboxItem[] {
		const shouldCarry = (item: InboxItem) =>
			!this.openInboxFence.admits(read, item) ||
			(Boolean(openMailboxRecord(item)) && read < this.latestMailbox) ||
			(conversationGate?.shouldCarry(item) ?? false);

		const incoming = items.filter(
			(item) =>
				!shouldCarry(item) &&
				this.acceptsSnoozed(read, item.snoozedChatMessageId) &&
				(conversationGate?.allows(item) ?? true)
		);
		this.observeSnoozed(read, incoming);

		const refs = new Set(incoming.map((item) => item.id));
		const messages = new Set(incoming.map((item) => item.snoozedChatMessageId));
		const carried = current.filter((item) => {
			if (refs.has(item.id)) return false;
			const id = item.snoozedChatMessageId;
			if (id && messages.has(id)) return false;
			const record = openMailboxRecord(item);
			const outsideOpenPage =
				record !== undefined &&
				!this.mailboxReferences.has(record.reference) &&
				this.mailboxLists(record);
			return (
				shouldCarry(item) ||
				((outsideOpenPage || id !== undefined) &&
					(conversationGate?.allows(item) ?? true) &&
					this.keepsInboxItem(item))
			);
		});
		return [...incoming, ...carried];
	}
}
