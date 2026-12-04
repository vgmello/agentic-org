// Resume cursors of the organization feed, `org:<organizationId>:<epoch>:<seq>`, and the messaging feed,
// `msg:<organizationId>:<incarnation>:<seq>` (agentic-org-web `sse.rs`, `sse/office_poll.rs`). Only this module knows
// these layouts and the load positions they come from: feature modules pass `FeedPositions` through opaquely.
import type { Position } from '$lib/proto';
import type { MessagingPosition } from '$lib/proto-chat';
import { asNum, asRec, asStr } from './decode';
import type { Scope } from './wire';

/** Where a load's data ends in each feed; an absent feed has no resumable position. */
export interface FeedPositions {
	org?: Position;
	messaging?: MessagingPosition;
}

type OrganizationScope = Extract<Scope, { kind: 'organization' }>;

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

/** The resume cursor that continues `organizationId`'s messaging feed after `position`. */
export function messagingFeedCursor(organizationId: string, position: MessagingPosition): string {
	return `msg:${organizationId}:${position.incarnation}:${position.seq}`;
}

/** The messaging position a cursor names, or undefined when it is not this organization's resumable cursor. */
export function messagingFeedPosition(
	organizationId: string,
	cursor: string
): MessagingPosition | undefined {
	const prefix = `msg:${organizationId}:`;
	if (!cursor.startsWith(prefix)) return;
	const match = /^([^:]+):(\d+)$/.exec(cursor.slice(prefix.length));
	if (!match) return;
	return readMessaging({ incarnation: match[1], seq: Number(match[2]) });
}

const count = (value: unknown) => {
	const n = asNum(value);
	return n !== undefined && Number.isSafeInteger(n) && n >= 0 ? n : undefined;
};

function readOrg(value: unknown): Position | undefined {
	const rec = asRec(value);
	const epoch = count(rec?.epoch);
	const seq = count(rec?.seq);
	if (epoch !== undefined && seq !== undefined) return { epoch, seq };
}

// The web splits cursors on `:`; an empty incarnation means the store, not the office, answered.
function readMessaging(value: unknown): MessagingPosition | undefined {
	const rec = asRec(value);
	const incarnation = asStr(rec?.incarnation);
	const seq = count(rec?.seq);
	if (incarnation && /^[\x21-\x39\x3b-\x7e]{1,128}$/.test(incarnation) && seq !== undefined)
		return { incarnation, seq };
}

/** The positions a load's untrusted result reports (`org_position`, `messaging_position`); invalid ones are absent. */
export function readFeedPositions(result: unknown): FeedPositions {
	const rec = asRec(result);
	const org = readOrg(rec?.org_position);
	const messaging = readMessaging(rec?.messaging_position);
	return { ...(org && { org }), ...(messaging && { messaging }) };
}

/**
 * The earlier of two starts per feed; a feed missing from either, or from another incarnation, has no position.
 * Returns `held` itself when nothing moves, so a caller can compare by identity.
 */
export function earliestPositions(held: FeedPositions, offered: FeedPositions): FeedPositions {
	const a = held.org;
	const b = offered.org;
	const org =
		a && b ? (b.epoch < a.epoch || (b.epoch === a.epoch && b.seq < a.seq) ? b : a) : undefined;
	const x = held.messaging;
	const y = offered.messaging;
	const messaging = x && y && x.incarnation === y.incarnation ? (y.seq < x.seq ? y : x) : undefined;
	if (org === a && messaging === x) return held;
	return { ...(org && { org }), ...(messaging && { messaging }) };
}

/**
 * The organization and messaging subscriptions that resume from `positions`. A stream request carries at most one
 * org and one msg cursor per organization; anything that ever merges subscribers into one request must pass
 * `earliestPositions` of all of them, never a newer one (the web resumes from the first cursor that parses).
 */
export function resumeFeeds(scope: OrganizationScope, positions: FeedPositions | undefined) {
	const { org, messaging } = positions ?? {};
	return [
		{
			scope,
			feed: 'organization' as const,
			...(org && { cursor: organizationFeedCursor(scope.org_id, org) })
		},
		{
			scope,
			feed: 'messaging' as const,
			...(messaging && { cursor: messagingFeedCursor(scope.org_id, messaging) })
		}
	];
}

/** Whether a stream may resume from `cursor`; organization and messaging feeds only resume from their own layout. */
export function isResumeCursor(scope: Scope, feed: string, cursor: string): boolean {
	if (scope.kind !== 'organization') return true;
	if (feed === 'organization') return organizationFeedPosition(scope.org_id, cursor) !== undefined;
	if (feed === 'messaging') return messagingFeedPosition(scope.org_id, cursor) !== undefined;
	return true;
}

/**
 * Merges a newly joining subscriber's `offered` cursor with the live stream's `held` cursor for
 * one `(scope, feed)` subscription, preserving the `earliestPositions` contract:
 * - A cursorless join on a cursor-bearing feed forces a cursorless rewind (`cursor: undefined, rewind: true`).
 * - A cursor-bearing join on an already-open cursorless stream (`openStream === true`) rewinds to `offered`.
 * - An earlier `organization` or `messaging` cursor (or mismatched incarnation) rewinds to the earlier / cursorless start.
 */
export function mergeFeedCursor(
	scope: Scope,
	feed: string,
	held: string | undefined,
	offered: string | undefined,
	openStream: boolean
): { cursor: string | undefined; rewind: boolean } {
	const resumable =
		scope.kind === 'organization' && (feed === 'organization' || feed === 'messaging');
	if (offered === undefined) {
		return resumable && held !== undefined
			? { cursor: undefined, rewind: true }
			: { cursor: held, rewind: false };
	}
	if (held === undefined) {
		return { cursor: offered, rewind: openStream };
	}
	if (held === offered) return { cursor: held, rewind: false };
	if (scope.kind === 'organization' && feed === 'organization') {
		const a = organizationFeedPosition(scope.org_id, held);
		const b = organizationFeedPosition(scope.org_id, offered);
		if (!a || !b) return { cursor: undefined, rewind: true };
		return b.epoch < a.epoch || (b.epoch === a.epoch && b.seq < a.seq)
			? { cursor: offered, rewind: true }
			: { cursor: held, rewind: false };
	}
	if (scope.kind === 'organization' && feed === 'messaging') {
		const a = messagingFeedPosition(scope.org_id, held);
		const b = messagingFeedPosition(scope.org_id, offered);
		if (!a || !b || a.incarnation !== b.incarnation) return { cursor: undefined, rewind: true };
		return b.seq < a.seq ? { cursor: offered, rewind: true } : { cursor: held, rewind: false };
	}
	return { cursor: held, rewind: false };
}
