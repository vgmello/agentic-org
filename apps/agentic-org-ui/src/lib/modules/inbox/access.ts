import { toAppError } from '$lib/proto';

/**
 * The Inbox read failed because the server refused this caller (structured `not_authorized`).
 * Only the owner may read the Inbox, so for anyone else this is "nothing to decide", not an outage.
 * Decided by the structured code and the viewer's role, never by message text.
 */
export function isInboxRefusedForNonOwner(error: unknown, viewerIsOwner: boolean): boolean {
	return !viewerIsOwner && toAppError(error).code === 'not_authorized';
}
