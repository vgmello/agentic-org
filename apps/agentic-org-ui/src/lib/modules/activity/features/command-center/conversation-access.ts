import { SvelteSet } from 'svelte/reactivity';

/** Ordering used by both Activity channels and the independent Inbox reads. */
export class ConversationAccess {
	private organizationId: string | undefined;
	private readonly allowed = new SvelteSet<string>();
	private sequence = 0;
	private latestListing = 0;
	private deniedThrough = 0;

	begin(organizationId: string): number {
		if (organizationId !== this.organizationId) {
			this.organizationId = organizationId;
			this.allowed.clear();
			this.latestListing = 0;
			this.deniedThrough = this.sequence;
		}
		return ++this.sequence;
	}

	allows(id: string | undefined): boolean {
		return id === undefined || this.allowed.has(id);
	}

	isFresh(read: number): boolean {
		return read > this.deniedThrough;
	}

	deny(conversationId: string): void {
		this.allowed.delete(conversationId);
		this.deniedThrough = this.sequence;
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
