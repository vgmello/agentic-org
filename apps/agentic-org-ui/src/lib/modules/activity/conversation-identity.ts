import { isOpenMailboxReference } from '$lib/platform/http/open-mailbox';
import type { InboxItem } from '$lib/modules/inbox/types';
import { splitSafeHref } from '$lib/platform/http/safe-url';
import type { ActivityRow } from './types';

export function inboxConversationId(item: InboxItem): string | undefined {
	if (!item.open) return undefined;
	const { pathname, suffix } = splitSafeHref(item.open.path);
	if (pathname !== '/chat' || !suffix.startsWith('?')) return undefined;
	return new URLSearchParams(suffix.split('#')[0]).get('c') || undefined;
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
