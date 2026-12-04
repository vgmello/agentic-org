import { badgeInitials as initialsOf, resolveActorDisplayName } from '$lib/format';
import { isWindowedRow } from '$lib/modules/activity/conversation-identity';
import { matchesQuery } from '$lib/modules/activity/filter';
import type { ActivityKind, ActivityQuery, ActivityRow } from '$lib/modules/activity/types';
import { KIND_WORD } from '$lib/modules/activity/types';
import type { InboxItem } from '$lib/modules/inbox/types';
import { dayKey, formatDate } from '$lib/modules/preferences';
import { memberById, owner } from '$lib/modules/organization/model';
import type { OrgSnapshot, WorkItemSummary } from '$lib/proto';
import {
	belongsOnlyToArchivedProjects,
	buildReviewInboxLookup,
	classifyAssemblyStage,
	extractWorkRefFromPath,
	extractWorkRefsFromText,
	inboxItemHref,
	isActionableWorkItem,
	isExcludedTerminalItem,
	resolveInboxProjectId,
	workItemHref
} from './assembly-stages';
import type { FeedPhase, StreamDayGroup, StreamEntry, StreamFilterTab } from './assembly-types';

function matchInboxForRow(
	row: ActivityRow,
	reviewInboxByRef: ReadonlyMap<string, InboxItem>,
	openInbox: readonly InboxItem[]
): InboxItem | undefined {
	const pathRef = extractWorkRefFromPath(row.href?.path);
	if (pathRef) {
		const found = reviewInboxByRef.get(pathRef);
		if (found) return found;
		return row.href?.path
			? openInbox.find((i) => i.kind !== 'problem' && i.open?.path === row.href?.path)
			: undefined;
	}
	if (row.href?.path) {
		const exact = openInbox.find((i) => i.open?.path === row.href?.path);
		if (exact) return exact;
	}
	for (const ref of extractWorkRefsFromText(row.text)) {
		const found = reviewInboxByRef.get(ref);
		if (found) return found;
	}
	return undefined;
}

function rowTone(row: ActivityRow, needsYou: boolean): StreamEntry['tone'] {
	if (row.run?.state === 'failed') return 'bad';
	if (needsYou) return 'warn';
	if (row.action === 'task-done' || row.action === 'merge' || row.run?.state === 'succeeded') {
		return 'ok';
	}
	return row.kind === 'conversation' ? 'sky' : 'accent';
}

function mapActivityRowToStreamEntry(
	row: ActivityRow,
	projectsById: ReadonlyMap<string, string>,
	inboxByRef: ReadonlyMap<string, InboxItem>,
	scopedOpenInbox: readonly InboxItem[],
	actionableWorkRefs: ReadonlySet<string>
): StreamEntry {
	const matchedInbox = matchInboxForRow(row, inboxByRef, scopedOpenInbox);
	const pathRef = extractWorkRefFromPath(row.href?.path);
	const rowRefs = pathRef ? [pathRef] : extractWorkRefsFromText(row.text);
	const needsYou = Boolean(matchedInbox) || rowRefs.some((ref) => actionableWorkRefs.has(ref));

	const actorName = resolveActorDisplayName(row.actor.name, row.actor.id, undefined);
	return {
		id: row.id,
		kind: row.kind,
		kindLabel: KIND_WORD[row.kind],
		actorName,
		actorInitials: initialsOf(actorName),
		actorKind: row.actor.kind,
		text: row.text,
		projects: row.projectIds
			.map((pid) => projectsById.get(pid))
			.filter((name): name is string => Boolean(name)),
		preview: row.preview ?? row.run?.outcome ?? row.run?.trigger,
		...(row.attachments?.length ? { attachments: row.attachments } : {}),
		...(row.thread ? { thread: row.thread } : {}),
		at: row.at,
		tone: rowTone(row, needsYou),
		href: row.href?.path ?? '/work',
		needsYou,
		inboxHref: matchedInbox ? inboxItemHref(matchedInbox.id) : undefined,
		inboxLabel: matchedInbox ? 'Review in Inbox' : undefined,
		inboxTitle: matchedInbox?.title,
		run: row.run
			? {
					id: row.run.id,
					state: row.run.state,
					trigger: row.run.trigger,
					outcome: row.run.outcome,
					log: row.run.log
				}
			: undefined
	};
}

function workItemTone(stage: string | null): StreamEntry['tone'] {
	if (stage === 'merged') return 'ok';
	if (stage === 'review') return 'warn';
	if (stage === 'ci') return 'sky';
	return 'accent';
}

export function deriveStreamEntries(
	snapshot: OrgSnapshot,
	scopedActivityRows: readonly ActivityRow[],
	scopedWorkItems: readonly WorkItemSummary[],
	scopedOpenInbox: readonly InboxItem[],
	inboxByRef: ReadonlyMap<string, InboxItem>,
	actionableWorkRefs: ReadonlySet<string>,
	ownerId: string,
	feedPhase: FeedPhase = 'ready',
	workPhase: FeedPhase = 'ready'
): StreamEntry[] {
	if (feedPhase !== 'ready') return [];

	const projectsById = new Map((snapshot.projects ?? []).map((p) => [p.id, p.name]));

	if (scopedActivityRows.length > 0) {
		return [...scopedActivityRows]
			.sort((a, b) => Date.parse(b.at) - Date.parse(a.at))
			.map((row) =>
				mapActivityRowToStreamEntry(
					row,
					projectsById,
					inboxByRef,
					scopedOpenInbox,
					actionableWorkRefs
				)
			);
	}

	if (workPhase !== 'ready') return [];

	return [...scopedWorkItems]
		.sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at))
		.map((item): StreamEntry => {
			const actor = memberById(snapshot, item.assignee_id) ?? memberById(snapshot, item.created_by);
			const actorName = actor?.name ?? 'Team';
			const projName = item.project_id ? projectsById.get(item.project_id) : undefined;
			const stage = classifyAssemblyStage(item, inboxByRef, ownerId);
			const linkedInbox =
				inboxByRef.get(item.short_id.toUpperCase()) ?? inboxByRef.get(item.id.toUpperCase());
			const needsYou = Boolean(linkedInbox) || isActionableWorkItem(item, ownerId);
			const kind: ActivityKind = item.kind === 'request' ? 'decision' : 'work';

			return {
				id: item.id,
				kind,
				kindLabel: KIND_WORD[kind],
				actorName,
				actorInitials: initialsOf(actorName),
				actorKind: actor?.kind === 'person' ? 'person' : 'agent',
				text: `${item.short_id} ${item.title} (${item.status.replace('_', ' ')})`,
				projects: projName ? [projName] : [],
				preview: item.blocked_reason ?? linkedInbox?.title,
				at: item.updated_at,
				tone: workItemTone(stage),
				href: workItemHref(item),
				needsYou,
				inboxHref: linkedInbox ? inboxItemHref(linkedInbox.id) : undefined,
				inboxLabel: linkedInbox ? 'Review in Inbox' : undefined,
				inboxTitle: linkedInbox?.title
			};
		});
}

const weekdayFormats = new Map<string, Intl.DateTimeFormat>();

function weekdayShort(date: Date, zone: string): string {
	let fmt = weekdayFormats.get(zone);
	if (!fmt) {
		fmt = new Intl.DateTimeFormat('en-GB', { timeZone: zone, weekday: 'short' });
		weekdayFormats.set(zone, fmt);
	}
	return fmt.format(date);
}

/** Exact calendar-day subtraction (`YYYY-MM-DD`) so 23h/25h DST transitions never skip Yesterday. */
function previousCalendarDayKey(isoDayKey: string): string {
	const [year, month, day] = isoDayKey.split('-').map(Number);
	const prev = new Date(Date.UTC(year, month - 1, day - 1));
	const y = String(prev.getUTCFullYear()).padStart(4, '0');
	const m = String(prev.getUTCMonth() + 1).padStart(2, '0');
	const d = String(prev.getUTCDate()).padStart(2, '0');
	return `${y}-${m}-${d}`;
}

function dayGroupLabel(
	date: Date | undefined,
	key: string,
	todayKey: string,
	yesterdayKey: string,
	zone: string,
	now: Date
): string {
	if (!date) return 'Earlier';
	if (key === todayKey) return 'Today';
	if (key === yesterdayKey) return 'Yesterday';
	return `${weekdayShort(date, zone)} ${formatDate(date, zone, now)}`;
}

/**
 * Groups stream entries chronologically by calendar day (`Today`, `Yesterday`, or formatted date)
 * in `zone`, sorting newest-first within and across day sections (`poc` commit `580b6715`).
 */
export function groupStreamEntriesByDay(
	entries: readonly StreamEntry[],
	nowMs: number,
	zone = 'UTC'
): StreamDayGroup[] {
	if (entries.length === 0) return [];
	const now = new Date(nowMs);
	const todayKey = dayKey(now, zone);
	const yesterdayKey = previousCalendarDayKey(todayKey);
	const ordered = entries
		.map((entry, index) => {
			const ms = Date.parse(entry.at);
			return { entry, index, ms: Number.isNaN(ms) ? -Infinity : ms };
		})
		.sort((a, b) => (a.ms !== b.ms ? b.ms - a.ms : a.index - b.index));

	const groups: StreamDayGroup[] = [];
	const byKey = new Map<string, StreamDayGroup>();
	for (const { entry, ms } of ordered) {
		const date = Number.isFinite(ms) ? new Date(ms) : undefined;
		const key = date ? dayKey(date, zone) : 'earlier';
		let group = byKey.get(key);
		if (!group) {
			const label = dayGroupLabel(date, key, todayKey, yesterdayKey, zone, now);
			group = { key, label, entries: [] };
			byKey.set(key, group);
			groups.push(group);
		}
		group.entries.push(entry);
	}
	return groups;
}

export function filterStreamEntries(
	entries: readonly StreamEntry[],
	tab: StreamFilterTab
): StreamEntry[] {
	if (tab === 'all') return [...entries];
	if (tab === 'needs_you') return entries.filter((e) => e.needsYou);
	return entries.filter((e) => e.kind === tab);
}

/**
 * A fresh feed page plus the earlier windowed rows it no longer lists (dropping any that now share a
 * snoozed chat message with a listed row), newest first and capped at `limit`. Every other source is
 * listed in full, so the page replaces its earlier rows.
 */
export function mergeFeedPage(
	previous: readonly ActivityRow[] | undefined,
	page: { rows: readonly ActivityRow[]; more: number },
	query: ActivityQuery,
	limit: number
): { rows: ActivityRow[]; more: number } {
	const ids = new Set(page.rows.map(({ id }) => id));
	const snoozedIds = new Set(page.rows.map((row) => row.snoozedChatMessageId));
	const carried =
		previous?.filter(
			(row) =>
				isWindowedRow(row) &&
				!ids.has(row.id) &&
				(!row.snoozedChatMessageId || !snoozedIds.has(row.snoozedChatMessageId)) &&
				matchesQuery(row, query)
		) ?? [];
	if (!carried.length) return { rows: [...page.rows], more: page.more };
	const rows = [...carried.reverse(), ...page.rows].sort(
		(a, b) => Date.parse(b.at) - Date.parse(a.at)
	);
	return { rows: rows.slice(0, limit), more: Math.max(page.more, rows.length - limit) };
}

/**
 * Derives stream entries specifically for the `Decisions` tab (`kind: 'decision'`), which
 * `matchesQuery` excludes from the default `kind: 'all'` feed.
 */
export function deriveDecisionStreamEntries(input: {
	snapshot: OrgSnapshot;
	decisionRows: readonly ActivityRow[];
	workItems: readonly WorkItemSummary[];
	inboxItems: readonly InboxItem[];
	projectScope: string;
	ownerId?: string;
	decisionPhase: FeedPhase;
	workPhase: FeedPhase;
	inboxPhase: FeedPhase;
}): StreamEntry[] {
	const {
		snapshot,
		decisionRows,
		workItems,
		inboxItems,
		projectScope,
		decisionPhase,
		workPhase,
		inboxPhase
	} = input;

	if (decisionPhase !== 'ready') return [];

	const resolvedOwnerId = input.ownerId ?? owner(snapshot)?.id ?? 'owner';
	const archivedProjectIds = new Set(
		(snapshot.projects ?? []).filter((p) => p.archived).map((p) => p.id)
	);
	const scopedProjectId = projectScope !== 'all' ? projectScope : undefined;

	const scopedDecisionRows = scopedProjectId
		? decisionRows.filter((row) => row.projectIds.includes(scopedProjectId))
		: decisionRows.filter(
				(row) => !belongsOnlyToArchivedProjects(row.projectIds, archivedProjectIds)
			);
	if (scopedDecisionRows.length === 0) return [];

	const workByRef = new Map<string, WorkItemSummary>();
	for (const item of workItems) {
		if (item.deleted) continue;
		workByRef.set(item.short_id.toUpperCase(), item);
		workByRef.set(item.id.toUpperCase(), item);
	}

	const allOpenInbox = inboxPhase === 'ready' ? inboxItems.filter((i) => i.state === 'open') : [];
	const scopedOpenInbox = scopedProjectId
		? allOpenInbox.filter((i) => resolveInboxProjectId(i, workByRef) === scopedProjectId)
		: allOpenInbox.filter((i) => {
				const pid = resolveInboxProjectId(i, workByRef);
				return !pid || !archivedProjectIds.has(pid);
			});
	const reviewInboxByRef = buildReviewInboxLookup(scopedOpenInbox);

	const actionableWorkRefs = new Set<string>();
	for (const item of workItems) {
		if (isExcludedTerminalItem(item) || !isActionableWorkItem(item, resolvedOwnerId)) continue;
		if (scopedProjectId && item.project_id !== scopedProjectId) continue;
		if (!scopedProjectId && item.project_id && archivedProjectIds.has(item.project_id)) continue;
		actionableWorkRefs.add(item.short_id.toUpperCase());
		actionableWorkRefs.add(item.id.toUpperCase());
	}

	return deriveStreamEntries(
		snapshot,
		scopedDecisionRows,
		[],
		scopedOpenInbox,
		reviewInboxByRef,
		actionableWorkRefs,
		resolvedOwnerId,
		decisionPhase,
		workPhase
	);
}
