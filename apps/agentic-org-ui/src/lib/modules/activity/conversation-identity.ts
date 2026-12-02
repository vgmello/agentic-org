import { isOpenMailboxReference, type InboxItem } from '$lib/modules/inbox';
import { splitSafeHref } from '$lib/platform/http/safe-url';
import type { ActivityRow } from './types';

export function inboxConversationId(item: InboxItem): string | undefined {
	if (!item.open) return undefined;
	const { pathname, suffix } = splitSafeHref(item.open.path);
	if (pathname !== '/chat' || !suffix.startsWith('?')) return undefined;
	return new URLSearchParams(suffix.split('#')[0]).get('c') || undefined;
}

const CHAT_ROW_PREFIX = 'chat:';

export function chatRowId(messageId: string): string {
	return `${CHAT_ROW_PREFIX}${messageId}`;
}

/**
 * A row from a source the feed reads through a window or a possibly incomplete listing: recent chat
 * messages, the truncated open mailbox and Snoozed Chat. A later page can omit such a row while it
 * is still current; access reconciliation prunes it once coverage proves it absent.
 */
export function isWindowedRow(row: ActivityRow): boolean {
	return (
		row.id.startsWith(CHAT_ROW_PREFIX) ||
		row.openMailbox !== undefined ||
		row.snoozedChatMessageId !== undefined
	);
}

export function rowConversationId(row: ActivityRow): string | undefined {
	return row.thread?.conversationId ?? row.conversationId;
}

/** Unified Inbox namespace for an open Office mailbox record, independent of its conversation. */
export function openMailboxRecord(
	item: InboxItem
): { reference: string; createdAtMs?: number } | undefined {
	if (item.state !== 'open' || !isOpenMailboxReference(item.id)) return undefined;
	return {
		reference: item.id,
		createdAtMs: item.created_at_inferred ? undefined : Date.parse(item.created_at)
	};
}
