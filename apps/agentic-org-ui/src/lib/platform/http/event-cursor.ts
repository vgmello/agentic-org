// The organization feed's resume cursor, `org:<organizationId>:<epoch>:<seq>` (agentic-org-web `sse.rs`
// `parse_org_cursor_seq`, `sse/office_poll.rs`). Only the event transport knows this layout: feature modules hand
// it a log position and get one back, and treat every other cursor as opaque.
import type { Position } from '$lib/proto';

/** The resume cursor that continues `organizationId`'s organization feed after `position`. */
export function organizationFeedCursor(organizationId: string, position: Position): string {
	return `org:${organizationId}:${position.epoch}:${position.seq}`;
}

/**
 * The log position an organization feed cursor names, or undefined when it belongs to another organization, is not
 * `<epoch>:<seq>` in decimal digits, or either number is beyond the safe integer range.
 */
export function organizationFeedPosition(
	organizationId: string,
	cursor: string
): Position | undefined {
	const prefix = `org:${organizationId}:`;
	if (!cursor.startsWith(prefix)) return;
	const match = /^(\d+):(\d+)$/.exec(cursor.slice(prefix.length));
	if (!match) return;
	const epoch = Number(match[1]);
	const seq = Number(match[2]);
	if (Number.isSafeInteger(epoch) && Number.isSafeInteger(seq)) return { epoch, seq };
}
