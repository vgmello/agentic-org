import { SvelteSet } from 'svelte/reactivity';
import type { OpenMailboxCoverage } from '$lib/platform/http/open-mailbox';
import type { InboxItem, SnoozedChatCoverage } from '$lib/modules/inbox';
import {
	inboxConversationId,
	openMailboxRecord,
	rowConversationId
} from '../../conversation-identity';
import type { ActivityRow } from '../../types';

export interface InboxPruning {
	openInbox: boolean;
	mailbox: boolean;
	snoozedChat: boolean;
}

/** Ordering used by both Activity channels and the independent Inbox reads. */
export class ConversationAccess {
	private organizationId: string | undefined;
	private readonly allowed = new SvelteSet<string>();
	private sequence = 0;
	private scopeStartedAfter = 0;
	private latestListing = 0;
	private deniedThrough = 0;
	private latestMailbox = 0;
	private openInboxDeniedThrough = 0;
	private mailboxReferences = new Set<string>();
	private mailboxCoveredAfterMs: number | undefined;
	private latestSnoozed = 0;
	private latestSnoozedObservation = 0;
	private snoozedMessageIds = new Set<string>();

	begin(organizationId: string): number {
		if (organizationId !== this.organizationId) {
			this.organizationId = organizationId;
			this.allowed.clear();
			this.latestListing = 0;
			this.latestMailbox = 0;
			this.openInboxDeniedThrough = this.sequence;
			this.latestSnoozed = 0;
			this.latestSnoozedObservation = 0;
			this.snoozedMessageIds.clear();
			this.scopeStartedAfter = this.sequence;
			this.deniedThrough = this.sequence;
		}
		return ++this.sequence;
	}

	allows(id: string | undefined): boolean {
		return id === undefined || this.allowed.has(id);
	}

	isInScope(read: number): boolean {
		return read > this.scopeStartedAfter;
	}

	isFresh(read: number): boolean {
		return read > this.deniedThrough;
	}

	deny(conversationId: string): void {
		this.allowed.delete(conversationId);
		this.deniedThrough = this.sequence;
	}

	denyInventory(): void {
		this.allowed.clear();
		this.deniedThrough = this.sequence;
	}

	reconcileInbox(
		read: number,
		openMailbox?: OpenMailboxCoverage,
		snoozedChat?: SnoozedChatCoverage
	): InboxPruning | undefined {
		const mailbox = this.reconcileMailbox(read, openMailbox);
		const openInbox = openMailbox?.denied === true;
		if (openInbox) this.openInboxDeniedThrough = this.sequence;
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

	keepsRow(row: ActivityRow, pruning?: InboxPruning): boolean {
		return (
			this.allows(rowConversationId(row)) &&
			(!pruning?.openInbox || !row.fromOpenInbox) &&
			(!pruning?.mailbox || this.mailboxLists(row.openMailbox)) &&
			(!pruning?.snoozedChat || this.snoozedLists(row.snoozedChatMessageId))
		);
	}

	keepsInboxItem(item: InboxItem, pruning?: InboxPruning): boolean {
		return (
			this.allows(inboxConversationId(item)) &&
			(!pruning?.openInbox || !item.fromOpenInbox) &&
			(!pruning?.mailbox || this.mailboxLists(openMailboxRecord(item))) &&
			(!pruning?.snoozedChat || this.snoozedLists(item.snoozedChatMessageId))
		);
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

	feedRows(read: number, rows: ActivityRow[], visible?: readonly string[]): ActivityRow[] {
		const ids = visible && new Set(visible);
		const incoming = rows.filter((row) => {
			const conversationId = rowConversationId(row);
			return (
				(!row.fromOpenInbox || read > this.openInboxDeniedThrough) &&
				(!row.openMailbox || read >= this.latestMailbox) &&
				this.acceptsSnoozed(read, row.snoozedChatMessageId) &&
				(!conversationId || (ids?.has(conversationId) && this.allows(conversationId)))
			);
		});
		this.observeSnoozed(read, incoming);
		return incoming;
	}

	mergeInbox(read: number, items: InboxItem[], current: InboxItem[] = []): InboxItem[] {
		const shouldCarry = (item: InboxItem) =>
			(item.fromOpenInbox === true && read <= this.openInboxDeniedThrough) ||
			(Boolean(openMailboxRecord(item)) && read < this.latestMailbox) ||
			(Boolean(inboxConversationId(item)) && !this.isFresh(read));
		const incoming = items.filter(
			(item) =>
				!shouldCarry(item) &&
				this.acceptsSnoozed(read, item.snoozedChatMessageId) &&
				this.allows(inboxConversationId(item))
		);
		this.observeSnoozed(read, incoming);
		const refs = new Set(incoming.map((item) => item.id));
		const messages = new Set(incoming.map((item) => item.snoozedChatMessageId));
		const carried = current.filter((item) => {
			if (refs.has(item.id)) return false;
			const id = item.snoozedChatMessageId;
			if (id && messages.has(id)) return false;
			return shouldCarry(item) || (id !== undefined && this.keepsInboxItem(item));
		});
		return [...incoming, ...carried];
	}

	/** Returns whether the fresh listing grants access to any previously unavailable conversation. */
	reconcile(read: number, ids: readonly string[]): boolean {
		if (!this.isFresh(read) || read < this.latestListing) return false;
		const next = new Set(ids);
		const added = ids.some((id) => !this.allowed.has(id));
		for (const id of this.allowed) {
			if (next.has(id)) continue;
			this.allowed.delete(id);
			this.deniedThrough = this.sequence;
		}
		for (const id of next) this.allowed.add(id);
		this.latestListing = read;
		return added;
	}
}
