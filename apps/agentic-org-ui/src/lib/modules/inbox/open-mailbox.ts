import { asNum, asRec, asStr } from '$lib/platform/http/decode';

const OWNER_INBOX_CANDIDATE_LIMIT = 51;

/** Extracts `<msg_id>` from a wire inbox reference (`<office_id>:msg:<msg_id>`). */
export function extractMessageId(reference: string): string | undefined {
	const match = /^[^:]+:msg:(.+)$/.exec(reference);
	return match?.[1] || undefined;
}

export function isOpenMailboxReference(reference: string): boolean {
	return extractMessageId(reference) !== undefined;
}

/** Raw Open Inbox visibility. A truncated listing covers only rows newer than its last timestamp. */
export interface OpenMailboxCoverage {
	references: readonly string[];
	/** The unified Inbox explicitly refused the current caller's read. */
	denied?: boolean;
	coveredAfterMs?: number;
}

export function openMailboxCoverage(raw: unknown): OpenMailboxCoverage | undefined {
	const result = asRec(raw);
	if (!result) return undefined;
	const { items, degraded, next_cursor } = result;
	if (
		!Array.isArray(items) ||
		!Array.isArray(degraded) ||
		!degraded.every((source) => typeof source === 'string') ||
		degraded.includes('mailbox')
	) {
		return undefined;
	}
	const references: string[] = [];
	for (const item of items) {
		const record = asRec(item);
		const reference = asStr(record?.ref) ?? asStr(record?.reference);
		if (!reference || !asStr(record?.summary)) return undefined;
		references.push(reference);
	}
	if (next_cursor === undefined) return { references };
	if (typeof next_cursor !== 'string' || !next_cursor) return undefined;
	// The Office selects mailbox entries by local sequence before sorting the unified page by time.
	const total = asNum(asRec(result.counts)?.total);
	const otherRows = references.filter((reference) => !isOpenMailboxReference(reference)).length;
	if (
		total === undefined ||
		!Number.isSafeInteger(total) ||
		total < items.length ||
		total - otherRows > OWNER_INBOX_CANDIDATE_LIMIT
	)
		return undefined;
	const coveredAfterMs = asNum(asRec(items.at(-1))?.created_at_ms);
	return coveredAfterMs === undefined || !Number.isSafeInteger(coveredAfterMs) || coveredAfterMs < 0
		? undefined
		: { references, coveredAfterMs };
}
