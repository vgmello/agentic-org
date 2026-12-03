import type { InboxItem } from './types';

/** A row that may carry data from the owner-only unified (Open) Inbox. */
type OpenInboxSourced = Pick<InboxItem, 'fromOpenInbox'>;

/**
 * Once the Open Inbox refuses the caller, its rows leave every view that shows them. The refusal
 * fences each read numbered up to and including the sequence it records: such a read may still
 * show rows from other sources, but never its Open Inbox rows. Later reads are unaffected.
 */
export class OpenInboxFence {
	#through = 0;

	/** Fences every read numbered up to and including `sequence`. */
	fence(sequence: number): void {
		this.#through = sequence;
	}

	/** Whether a row from `read` may be shown. */
	admits(read: number, row: OpenInboxSourced): boolean {
		return !row.fromOpenInbox || read > this.#through;
	}

	/** The rows from `read` that may be shown: the same array when the fence does not cover `read`. */
	admit<T extends OpenInboxSourced>(read: number, rows: T[]): T[] {
		return read > this.#through ? rows : withoutOpenInbox(rows);
	}
}

/** What stays shown after an Open Inbox refusal: every row the Open Inbox did not supply. */
export function withoutOpenInbox<T extends OpenInboxSourced>(rows: readonly T[]): T[] {
	return rows.filter((row) => !row.fromOpenInbox);
}
