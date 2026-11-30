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
