// Mock for src/lib/modules/activity/api.ts under `bun run dev:mock`. Rows and threads are JSON with times given
// as minutes ago; people, teams and projects come from the org mock so IDs match the other pages. New rows
// "arrive" every ten seconds (six in all) so the live behaviour can be seen.
import { orgApi } from '$lib/modules/organization/api';
import type { ActivityApi } from '../../../src/lib/modules/activity/api';
import { matchesQuery } from '../../../src/lib/modules/activity/filter';
import type {
	ActivityActor,
	ActivityRow,
	ActivityRun,
	ActivityThread,
	ThreadMessage
} from '../../../src/lib/modules/activity/types';
import { mockLatency, mockMode, POC_ORG_ID } from '../mock-mode';
import { pocActivityRows } from '../poc-dataset';
import arrivals from '../data/activity/arrivals.json' with { type: 'json' };
import rowData from '../data/activity/rows.json' with { type: 'json' };
import threadData from '../data/activity/threads.json' with { type: 'json' };

const MINUTE = 60_000;
interface OrgActivityState {
	rows: ActivityRow[];
	people: Map<string, ActivityActor>;
	listeners: Set<() => void>;
	arrived: number;
	timer?: ReturnType<typeof setInterval>;
}
const orgStates = new Map<string, OrgActivityState>();
let failedOlderRead = false;
let threadRevalidation: 'unavailable' | 'revoked' | 'updated' | undefined;
let feedAccess: 'revoked' | 'granted' | undefined;
const pendingLoads = new Map<
	string,
	Promise<{
		snapshot: Awaited<ReturnType<typeof orgApi.view>>['snapshot'];
		state: OrgActivityState;
	}>
>();

function arriveFor(organizationId: string, state: OrgActivityState) {
	if (organizationId === POC_ORG_ID) return;
	if (state.arrived >= arrivals.length || mockMode().includes('quiet')) return;
	const next = arrivals[state.arrived++];
	const row: ActivityRow = {
		id: `live-${state.arrived}`,
		at: new Date().toISOString(),
		actor: state.people.get(next.actor) ?? { id: next.actor, name: next.actor, kind: 'agent' },
		kind: next.kind as ActivityRow['kind'],
		action: next.action as ActivityRow['action'],
		text: next.text,
		...('preview' in next && next.preview ? { preview: next.preview as string } : {}),
		teamIds: next.teams,
		projectIds: next.projects,
		memberIds: next.members,
		...('thread' in next && next.thread
			? { thread: { ...next.thread, conversationId: next.thread.id } }
			: {})
	};
	state.rows = [row, ...state.rows];
	for (const listener of state.listeners) listener();
}

async function load(organizationId: string) {
	const existing = orgStates.get(organizationId);
	if (existing) {
		const { snapshot } = await orgApi.view(organizationId);
		return { snapshot, state: existing };
	}
	const inflight = pendingLoads.get(organizationId);
	if (inflight) return inflight;
	const promise = (async () => {
		const { snapshot } = await orgApi.view(organizationId);
		const people = new Map<string, ActivityActor>(
			snapshot.members.map((m) => [m.id, { id: m.id, name: m.name, kind: m.kind }])
		);
		let rows: ActivityRow[];
		if (organizationId === POC_ORG_ID) {
			rows = pocActivityRows();
		} else {
			const base = Date.now();
			const actor = (id: string): ActivityActor =>
				people.get(id) ?? { id, name: id, kind: 'agent' };
			rows = rowData.map((r) => {
				const data = r as typeof r & {
					run?: {
						id: string;
						member: string;
						state: string;
						start_ago: number;
						dur?: number;
						trigger: string;
						outcome?: string;
						log?: string[];
					};
				};
				let run: ActivityRun | undefined;
				if (data.run) {
					const started = base - data.run.start_ago * MINUTE;
					run = {
						id: data.run.id,
						memberId: data.run.member,
						state: data.run.state as ActivityRun['state'],
						started_at: new Date(started).toISOString(),
						...(data.run.dur
							? { ended_at: new Date(started + data.run.dur * MINUTE).toISOString() }
							: {}),
						trigger: data.run.trigger,
						...(data.run.outcome ? { outcome: data.run.outcome } : {}),
						...(data.run.log ? { log: data.run.log } : {})
					};
				}
				return {
					id: r.id,
					at: new Date(base - r.ago * MINUTE).toISOString(),
					actor: actor(r.actor),
					kind: r.kind as ActivityRow['kind'],
					action: r.action as ActivityRow['action'],
					text: r.text,
					...('preview' in r && r.preview ? { preview: r.preview as string } : {}),
					...('href' in r && r.href ? { href: r.href as ActivityRow['href'] } : {}),
					teamIds: r.teams ?? [],
					projectIds: r.projects ?? [],
					memberIds: r.members ?? [],
					...('status' in r && r.status ? { status: true } : {}),
					...('thread' in r && r.thread
						? { thread: { ...r.thread, conversationId: r.thread.id } }
						: {}),
					...(run ? { run } : {})
				};
			});
		}
		const state: OrgActivityState = {
			rows,
			people,
			listeners: new Set(),
			arrived: 0
		};
		orgStates.set(organizationId, state);
		return { snapshot, state };
	})().finally(() => {
		pendingLoads.delete(organizationId);
	});
	pendingLoads.set(organizationId, promise);
	return promise;
}

export const activityApi: ActivityApi = {
	async feed(organizationId, query, limit) {
		const { state } = await load(organizationId);
		await mockLatency();
		const mode = mockMode();
		if (mode.includes('error')) throw new Error('The office did not answer in time.');
		const empty = mode.includes('empty');
		const mailboxScenario = mode.includes('conversationaccess');
		const showMailbox = mailboxScenario && feedAccess !== 'revoked';
		const mailboxReference = 'mock-office:msg:m-open';
		const matching = empty
			? []
			: state.rows
					.flatMap((row): ActivityRow[] => {
						if (
							row.id !== 'a4' ||
							!(mode.includes('threadinvalidation') || mode.includes('conversationaccess')) ||
							!row.thread
						)
							return [row];
						return [
							{
								...row,
								attachments: [
									{
										id: 'revoked-thread-pdf',
										filename: 'Milestone brief.pdf',
										title: '',
										uploaded_by_employee_id: row.actor.id,
										mime_type: 'application/pdf',
										byte_count: 130,
										artifact_status: 'final',
										created_at: row.at
									}
								]
							},
							{
								...row,
								id: 'a4-sibling',
								preview: 'Another message in the same conversation.',
								thread: { ...row.thread, id: 'th-2-sibling' }
							},
							...(showMailbox
								? [
										{
											...row,
											id: `inbox:${mailboxReference}`,
											thread: undefined,
											text: 'Owner Inbox message',
											preview: 'Message-only Inbox preview.',
											href: { path: '/chat?m=m-open', label: 'Open in Chat' },
											openMailbox: { reference: mailboxReference }
										}
									]
								: [])
						];
					})
					.filter((row) => matchesQuery(row, query))
					.sort((a, b) => b.at.localeCompare(a.at));
		const authorizedConversationIds = state.rows.flatMap(({ thread }) =>
			thread && !(feedAccess === 'revoked' && thread.conversationId === 'th-2')
				? [thread.conversationId]
				: []
		);
		return {
			rows: matching.slice(0, limit),
			authorizedConversationIds,
			...(mailboxScenario
				? { openMailbox: { references: showMailbox ? [mailboxReference] : [] } }
				: {}),
			more: Math.max(0, matching.length - limit),
			organizationEmpty: empty,
			sources: {
				messaging: mode.includes('messaging') ? 'not-connected' : 'connected',
				git: mode.includes('git') ? 'paused' : 'ok'
			}
		};
	},
	async options(organizationId) {
		const { snapshot } = await load(organizationId);
		return {
			teams: snapshot.teams
				.map(({ id, name }) => ({ id, name }))
				.sort((a, b) => a.name.localeCompare(b.name)),
			members: snapshot.members
				.map(({ id, name }) => ({ id, name }))
				.sort((a, b) => a.name.localeCompare(b.name)),
			projects: (snapshot.projects ?? [])
				.filter((p) => !p.archived)
				.map(({ id, name }) => ({ id, name }))
				.sort((a, b) => a.name.localeCompare(b.name))
		};
	},
	async thread(
		organizationId,
		{ id: threadId, conversationId },
		signal,
		cursor
	): Promise<ActivityThread> {
		const { state } = await load(organizationId);
		await mockLatency();
		signal?.throwIfAborted();
		if (conversationId === 'th-2' && threadRevalidation && threadRevalidation !== 'updated') {
			window.dispatchEvent(new Event('mock-activity-thread-revalidated'));
			if (threadRevalidation === 'revoked') {
				throw {
					source: 'api',
					code: 'not_authorized',
					message: 'This conversation is not available to you.'
				};
			}
			throw new Error('The office could not read this thread.');
		}
		if (mockMode().includes('threaderror'))
			throw new Error('The office could not read this thread.');
		const found = (
			threadData as Record<
				string,
				{
					counterpart: string;
					owner_may_reply: boolean;
					messages: { from: string; ago: number; body: string | null }[];
				}
			>
		)[threadId];
		if (!found) throw new Error('This thread is not available to you.');
		const base = Date.now();
		const paged = mockMode().includes('threadpaged');
		const messages: ThreadMessage[] = found.messages.map((m, index) => ({
			id: `${threadId}-${index}`,
			at: new Date(base - m.ago * MINUTE).toISOString(),
			from: state.people.get(m.from) ?? { id: m.from, name: m.from, kind: 'agent' as const },
			...(m.body === null ? {} : { body: m.body })
		}));
		if (paged && threadRevalidation === 'updated') {
			const last = messages.at(-1);
			if (last) {
				messages.push({
					...last,
					id: `${threadId}-live-reply`,
					at: new Date(base).toISOString(),
					body: 'Reply posted while this thread was open'
				});
			}
		}
		const first = messages[0];
		if (paged && first) {
			first.attachments = [
				{
					id: 'thread-brief',
					filename: threadRevalidation === 'updated' ? 'Updated brief.pdf' : 'Previous brief.pdf',
					title: '',
					uploaded_by_employee_id: first.from.id,
					mime_type: 'application/pdf',
					byte_count: 130,
					artifact_status: 'final',
					created_at: first.at
				}
			];
		}
		if (first && mockMode().includes('threadimage')) {
			first.attachments = [
				{
					id: '0193a5c0-0000-7000-8000-000000000096',
					filename: 'Thread map.png',
					title: '',
					uploaded_by_employee_id: first.from.id,
					mime_type: 'image/png',
					byte_count: 70,
					artifact_status: 'final',
					created_at: first.at
				}
			];
		}
		if (cursor !== undefined && mockMode().includes('threadpaged-revoked')) {
			throw {
				source: 'api',
				code: 'not_found',
				message: 'That conversation is no longer available.'
			};
		}
		if (paged && cursor !== undefined && !failedOlderRead) {
			failedOlderRead = true;
			throw new Error('The office could not load older messages.');
		}
		return {
			id: threadId,
			counterpart: state.people.get(found.counterpart) ?? {
				id: found.counterpart,
				name: found.counterpart,
				kind: 'agent'
			},
			ownerMayReply: found.owner_may_reply,
			messages:
				paged && cursor !== undefined
					? [
							{
								...messages[0],
								id: `${threadId}-older`,
								at: new Date(base - 60 * MINUTE).toISOString(),
								body: 'Earlier thread message',
								attachments: undefined
							},
							messages[0]
						]
					: messages,
			...(paged && cursor === undefined ? { nextCursor: 30 } : {})
		};
	},
	onThreadInvalidated(_organizationId, onInvalidated) {
		const mode = mockMode();
		if (
			typeof window === 'undefined' ||
			!(mode.includes('threadinvalidation') || mode.includes('threadpaged'))
		)
			return () => {};
		const listener = (event: Event) => {
			if (!(event instanceof CustomEvent)) return;
			const state: unknown = event.detail;
			if (state !== 'revoked' && state !== 'unavailable' && state !== 'updated') return;
			threadRevalidation = state;
			onInvalidated();
		};
		window.addEventListener('mock-activity-thread-invalidated', listener);
		return () => window.removeEventListener('mock-activity-thread-invalidated', listener);
	},
	async subscribe(organizationId, _positions, onChange, signal) {
		const { state } = await load(organizationId);
		signal?.throwIfAborted();
		const listener = () => {
			if (!signal?.aborted) onChange();
		};
		const changeAccess = (event: Event) => {
			if (!(event instanceof CustomEvent)) return;
			const detail: unknown = event.detail;
			if (detail !== 'revoked' && detail !== 'granted') return;
			feedAccess = detail;
			listener();
		};
		window.addEventListener('mock-activity-conversation-access', changeAccess);
		state.listeners.add(listener);
		if (organizationId !== POC_ORG_ID) {
			state.timer ??= setInterval(() => arriveFor(organizationId, state), 10_000);
		}
		return () => {
			window.removeEventListener('mock-activity-conversation-access', changeAccess);
			state.listeners.delete(listener);
			if (state.listeners.size === 0 && state.timer) {
				clearInterval(state.timer);
				state.timer = undefined;
			}
		};
	}
};
