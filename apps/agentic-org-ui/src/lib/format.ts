import type { WorkItemSummary } from '$lib/proto';

const RAW_UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** True when a string is a raw hyphenated UUID that must never be shown as a human name or initials. */
export function isRawUuid(value: string | undefined): boolean {
	return !!value && RAW_UUID_RE.test(value.trim());
}

/**
 * Resolves a human-readable actor display name from a stored wire name and optional directory record.
 * Prefers the stored non-UUID name, falls back to the directory name when the wire sent only an ID,
 * and never leaks a raw UUID (falling back to `fallback`, e.g. `"Former member"`).
 */
export function resolveActorDisplayName(
	rawName: string | undefined,
	rawId: string | undefined,
	resolvedName: string | undefined,
	fallback = 'Former member'
): string {
	const trimmedRaw = rawName?.trim() ?? '';
	const trimmedResolved = resolvedName?.trim() ?? '';
	const rawIsUuid = isRawUuid(trimmedRaw);
	const rawMatchesId = !!rawId && trimmedRaw === rawId;
	if (trimmedRaw && !rawIsUuid && !rawMatchesId) return trimmedRaw;
	if (trimmedResolved && !isRawUuid(trimmedResolved)) return trimmedResolved;
	if (trimmedRaw && !rawIsUuid) return trimmedRaw;
	return fallback;
}

/** Up to two capital letters for an avatar: the first letters of the first and last word. */
export function initialsOf(name: string): string {
	const parts = name.trim().split(/\s+/).filter(Boolean);
	if (parts.length === 0) return '?';
	const first = [...parts[0]][0];
	const last = parts.length > 1 ? [...parts[parts.length - 1]][0] : '';
	return (first + last).toUpperCase();
}

/** Two-letter badge initials: first two letters for single-word names, first+last for multi-word names. */
export function badgeInitials(name: string): string {
	const parts = name.trim().split(/\s+/).filter(Boolean);
	if (parts.length === 0) return '?';
	if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
	return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
}

/** Concise relative timestamp label (`Just now`, `12m ago`, `3h ago`, `2d ago`). */
export function relativeAge(iso: string, nowMs: number): string {
	const ts = Date.parse(iso);
	if (Number.isNaN(ts)) return 'recently';
	const diffMin = Math.max(0, Math.round((nowMs - ts) / 60_000));
	if (diffMin < 2) return 'Just now';
	if (diffMin < 60) return `${diffMin}m ago`;
	const diffH = Math.round(diffMin / 60);
	if (diffH < 24) return `${diffH}h ago`;
	const diffD = Math.round(diffH / 24);
	return `${diffD}d ago`;
}

/** Whether a work item has reached its completed state across tasks, bugs, and requests. */
export function isItemDone(item: WorkItemSummary): boolean {
	if (item.deleted) return false;
	return (
		(item.kind === 'task' && item.status === 'done') ||
		(item.kind === 'bug' && item.status === 'closed') ||
		(item.kind === 'request' && item.status === 'approved')
	);
}
