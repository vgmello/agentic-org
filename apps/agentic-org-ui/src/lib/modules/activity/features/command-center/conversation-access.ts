import { SvelteSet } from 'svelte/reactivity';
import type { OpenMailboxCoverage } from '$lib/platform/http/open-mailbox';
import type { InboxItem } from '$lib/modules/inbox/types';
import {
	inboxConversationId,
	openMailboxRecord,
	rowConversationId
} from '../../conversation-identity';
import type { ActivityRow } from '../../types';

/** Ordering used by both Activity channels and the independent Inbox reads. */
export class ConversationAccess {
	private organizationId: string | undefined;
	private readonly allowed = new SvelteSet<string>();
	private sequence = 0;
	private scopeStartedAfter = 0;
	private latestListing = 0;
	private deniedThrough = 0;
	private latestMailbox = 0;
	private mailboxReferences = new Set<string>();
	private mailboxCoveredAfterMs: number | undefined;

	begin(organizationId: string): number {
		if (organizationId !== this.organizationId) {
			this.organizationId = organizationId;
			this.allowed.clear();
			this.latestListing = 0;
			this.latestMailbox = 0;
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

	reconcileMailbox(read: number, coverage?: OpenMailboxCoverage): boolean {
		if (!coverage || read <= this.latestMailbox) return false;
		this.latestMailbox = read;
		this.mailboxReferences = new Set(coverage.references);
		this.mailboxCoveredAfterMs = coverage.coveredAfterMs;
		return true;
	}

	mailboxLists(record: ActivityRow['openMailbox']): boolean {
		if (!record || this.mailboxReferences.has(record.reference)) return true;
		const boundary = this.mailboxCoveredAfterMs;
		return (
			boundary !== undefined && !(record.createdAtMs !== undefined && record.createdAtMs > boundary)
		);
	}

	feedRows(read: number, rows: ActivityRow[], visible?: readonly string[]): ActivityRow[] {
		const ids = visible && new Set(visible);
		return rows.filter((row) => {
			const conversationId = rowConversationId(row);
			return (
				(!row.openMailbox || read >= this.latestMailbox) &&
				(!conversationId || (ids?.has(conversationId) && this.allows(conversationId)))
			);
		});
	}

	mergeInbox(read: number, items: InboxItem[], current: InboxItem[] = []): InboxItem[] {
		const shouldCarry = (item: InboxItem) =>
			(Boolean(openMailboxRecord(item)) && read < this.latestMailbox) ||
			(Boolean(inboxConversationId(item)) && !this.isFresh(read));
		return [
			...items.filter((item) => !shouldCarry(item) && this.allows(inboxConversationId(item))),
			...current.filter(shouldCarry)
		];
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
