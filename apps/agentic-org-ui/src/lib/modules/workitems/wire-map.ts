import type { Member, OrgSnapshot, Team } from '$lib/proto';
import { decodeAttachmentMetaList } from '$lib/platform/http/attachments-meta';
import { asRec, asStrList, reqStrs } from '$lib/platform/http/decode';
import { isOpen } from './present';
import { describeChange } from './task-history';
import type { PrivateNote } from './private-note-types';
import { decodeTaskRun } from './task-run';
import type {
	ActivityEvent,
	Attribution,
	BugDetails,
	ChecklistStep,
	Choices,
	Comment,
	EmployeeChoice,
	EmployeeRef,
	OutputItem,
	Priority,
	ProjectChoice,
	ProjectRef,
	Ref,
	RequestDetails,
	Resolution,
	Severity,
	TaskDetail,
	TaskLink,
	TaskRow,
	TaskStatus,
	TaskTime,
	TaskType,
	TeamChoice,
	Viewer
} from './types';

import type {
	WireChecklistStep,
	WirePrivateNote,
	WireProject,
	WireTaskComment,
	WireTaskEvent,
	WireTaskInspect,
	WireTaskRefSummary,
	WireTaskView
} from './wire-types';

export interface OrgLookup {
	snapshot: OrgSnapshot;
	teamsById: ReadonlyMap<string, Team>;
	membersById: ReadonlyMap<string, Member>;
	projectsById: ReadonlyMap<string, WireProject>;
}

const VALID_TYPES = new Set<TaskType>(['task', 'bug', 'request']);
const VALID_STATUSES = new Set<TaskStatus>(['todo', 'in_progress', 'blocked', 'cancelled', 'done']);
const VALID_PRIORITIES = new Set<Priority>(['urgent', 'high', 'normal', 'low']);
const VALID_SEVERITIES = new Set<Severity>(['critical', 'major', 'minor', 'trivial']);
const VALID_RESOLUTIONS = new Set<Resolution>([
	'fixed',
	'duplicate',
	'wont_fix',
	'cant_reproduce',
	'completed',
	'cancelled'
]);

export function buildOrgLookup(snapshot: OrgSnapshot, projects: WireProject[]): OrgLookup {
	return {
		snapshot,
		teamsById: new Map(snapshot.teams.map((t) => [t.id, t])),
		membersById: new Map(snapshot.members.map((m) => [m.id, m])),
		projectsById: new Map(projects.map((p) => [p.id, p]))
	};
}

export function mapTaskType(raw: string | undefined): TaskType {
	return raw && VALID_TYPES.has(raw as TaskType) ? (raw as TaskType) : 'task';
}

export function mapTaskStatus(raw: string | undefined): TaskStatus {
	return raw && VALID_STATUSES.has(raw as TaskStatus) ? (raw as TaskStatus) : 'todo';
}

export function mapPriority(raw: string | undefined): Priority {
	return raw && VALID_PRIORITIES.has(raw as Priority) ? (raw as Priority) : 'normal';
}

export function mapSeverity(raw: string | null | undefined): Severity | null {
	return raw && VALID_SEVERITIES.has(raw as Severity) ? (raw as Severity) : null;
}

export function mapResolution(raw: string | null | undefined): Resolution | null {
	// The office matches resolution words case-insensitively (`tasks/features/transition.rs`).
	const word = raw?.trim().toLowerCase();
	return word && VALID_RESOLUTIONS.has(word as Resolution) ? (word as Resolution) : null;
}

export function mapEmployeeRef(
	id: string | null | undefined,
	membersById: ReadonlyMap<string, Member>,
	fallbackKind?: string
): EmployeeRef {
	if (id) {
		const found = membersById.get(id);
		if (found) {
			return {
				id: found.id,
				name: found.name,
				kind: found.kind === 'agent' ? 'agent' : 'person',
				...(found.agent?.status === 'offboarded' ? { former: true } : {})
			};
		}
	}
	return {
		id: id || 'system',
		name: id || 'System',
		kind: fallbackKind === 'agent' ? 'agent' : 'person'
	};
}

function mapTeamRef(id: string, teamsById: ReadonlyMap<string, Team>): Ref {
	const team = teamsById.get(id);
	return { id, name: team ? team.name : id };
}

function mapProjectRef(
	id: string | null | undefined,
	projectsById: ReadonlyMap<string, WireProject>
): ProjectRef | null {
	if (!id) return null;
	const project = projectsById.get(id);
	return project ? { id: project.id, name: project.name, number: project.number } : null;
}

function teamPath(team: Team, byId: ReadonlyMap<string, Team>): string {
	const names: string[] = [];
	const seen = new Set<string>();
	let current: Team | undefined = team;
	while (current && !seen.has(current.id)) {
		seen.add(current.id);
		names.unshift(current.name);
		current = current.owner_team_id ? byId.get(current.owner_team_id) : undefined;
	}
	return names.join(' › ');
}

export function buildViewer(
	lookup: OrgLookup,
	context: { employeeId?: string; isAdmin: boolean } | undefined
): Viewer {
	const member = context?.employeeId ? lookup.membersById.get(context.employeeId) : undefined;
	if (!member) {
		return { employee: null, teamIds: [], owner: Boolean(context?.isAdmin) };
	}
	const teamIds = new Set<string>();
	if (member.home_team_id) teamIds.add(member.home_team_id);
	for (const t of lookup.snapshot.teams) {
		if (t.lead_member_id === member.id) teamIds.add(t.id);
	}
	return {
		employee: mapEmployeeRef(member.id, lookup.membersById),
		teamIds: [...teamIds],
		owner: Boolean(member.owner || context?.isAdmin)
	};
}

export function buildChoices(lookup: OrgLookup, projects: WireProject[]): Choices {
	const teams: TeamChoice[] = lookup.snapshot.teams
		.map((t) => ({ id: t.id, name: t.name, path: teamPath(t, lookup.teamsById) }))
		.sort((a, b) => a.path.localeCompare(b.path));
	const employees: EmployeeChoice[] = lookup.snapshot.members
		.filter((m) => m.agent?.status !== 'offboarded')
		.map((m) => ({
			id: m.id,
			name: m.name,
			kind: m.kind === 'agent' ? ('agent' as const) : ('person' as const),
			...(m.agent?.role ? { role: m.agent.role } : {})
		}))
		.sort((a, b) => a.name.localeCompare(b.name));
	const projectChoices: ProjectChoice[] = projects
		.map((p) => ({
			id: p.id,
			name: p.name,
			number: p.number,
			ownerTeam: mapTeamRef(p.owner_team_id, lookup.teamsById),
			archived: p.archived
		}))
		.sort((a, b) => a.name.localeCompare(b.name));
	const rootTeams = lookup.snapshot.teams.filter((t) => !t.owner_team_id);
	const organizationName = rootTeams.length === 1 ? rootTeams[0].name : '';
	return {
		teams,
		employees,
		projects: projectChoices,
		organizationName
	};
}

export function mapTaskRow(wire: WireTaskView, lookup: OrgLookup, requiredLeft = 0): TaskRow {
	const createdAt = wire.created_at ?? new Date().toISOString();
	const updatedAt = wire.updated_at ?? createdAt;
	return {
		id: wire.id,
		ref: wire.key,
		revision: wire.revision,
		type: mapTaskType(wire.type),
		title: wire.title,
		status: mapTaskStatus(wire.status),
		priority: mapPriority(wire.priority),
		severity: mapSeverity(wire.severity),
		effort: wire.effort ?? null,
		project: mapProjectRef(wire.project_id, lookup.projectsById),
		team: mapTeamRef(wire.team_id, lookup.teamsById),
		assignedTeam: wire.assigned_team_id
			? mapTeamRef(wire.assigned_team_id, lookup.teamsById)
			: null,
		assignee: wire.assignee_id ? mapEmployeeRef(wire.assignee_id, lookup.membersById) : null,
		reporter: mapEmployeeRef(wire.created_by_id, lookup.membersById, wire.created_by_kind),
		createdAt,
		updatedAt,
		statusAt: updatedAt,
		checklist: {
			done: wire.checklist_done ?? 0,
			total: wire.checklist_total ?? 0,
			requiredLeft
		},
		blockedReason: wire.blocked_reason ?? null,
		reopenCount: wire.details?.reopen_count ?? 0,
		needsMe: null,
		budget: null
	};
}

export function mapTaskLink(raw: WireTaskRefSummary): TaskLink {
	return {
		id: raw.id,
		ref: raw.key,
		type: mapTaskType(raw.type),
		title: raw.title,
		status: mapTaskStatus(raw.status)
	};
}

function mapChecklistSteps(
	raw: WireChecklistStep[] | undefined,
	lookup: OrgLookup
): ChecklistStep[] {
	return [...(raw ?? [])]
		.sort((a, b) => a.position - b.position)
		.map((s) => ({
			id: s.id,
			text: s.text,
			required: s.required,
			done: s.done,
			revision: s.revision,
			...(s.done && s.checked_at && s.checked_by_employee_id
				? {
						checked: {
							at: s.checked_at,
							by: mapEmployeeRef(s.checked_by_employee_id, lookup.membersById)
						}
					}
				: {})
		}));
}

function mapComments(raw: WireTaskComment[] | undefined, lookup: OrgLookup): Comment[] {
	return [...(raw ?? [])]
		.sort((a, b) => a.position - b.position)
		.map((c) => ({
			id: c.id,
			kind: 'comment' as const,
			author: mapEmployeeRef(c.author_id, lookup.membersById),
			at: c.created_at,
			body: c.body_markdown,
			attachments: decodeAttachmentMetaList(c.attachments)
		}));
}

function mapActivity(
	raw: WireTaskEvent[] | undefined,
	taskType: TaskType,
	lookup: OrgLookup
): ActivityEvent[] {
	return [...(raw ?? [])]
		.sort((a, b) => b.revision - a.revision)
		.map((ev) => {
			const desc = describeChange(ev.change, taskType, lookup);
			return {
				id: `${ev.task_id}:${ev.revision}`,
				at: ev.occurred_at ?? new Date().toISOString(),
				actor: ev.actor_id ? mapEmployeeRef(ev.actor_id, lookup.membersById, ev.actor_kind) : null,
				...desc
			};
		});
}

function mapOutputFiles(task: WireTaskView): OutputItem[] {
	const paths = [...new Set([...(task.modified_files ?? []), ...(task.reference_files ?? [])])];
	return paths.map((p, idx) => ({
		id: `file-${idx}-${p}`,
		kind: 'file' as const,
		label: p
	}));
}

function mapTaskTime(row: TaskRow, history?: WireTaskEvent[]): TaskTime {
	const createdMs = Date.parse(row.createdAt);
	const endMs = isOpen(row.status) ? Date.now() : Date.parse(row.updatedAt);
	const leadSeconds =
		Number.isFinite(createdMs) && Number.isFinite(endMs)
			? Math.max(0, Math.floor((endMs - createdMs) / 1000))
			: null;
	const firstStart = history
		?.filter(
			(e) => e.change?.type === 'status_changed' && e.change?.to === 'in_progress' && e.occurred_at
		)
		.sort((a, b) => a.revision - b.revision)[0]?.occurred_at;
	const startedAt = firstStart ?? (row.status === 'in_progress' ? row.createdAt : null);
	const startedMs = startedAt ? Date.parse(startedAt) : Number.NaN;
	const cycleSeconds =
		Number.isFinite(startedMs) && Number.isFinite(endMs)
			? Math.max(0, Math.floor((endMs - startedMs) / 1000))
			: null;
	return {
		createdAt: row.createdAt,
		startedAt,
		startUnavailable: false,
		open: isOpen(row.status),
		leadSeconds,
		cycleSeconds,
		waitingOnYouSeconds: 0,
		blockedSeconds: 0
	};
}

function mapBugDetails(
	wire: WireTaskView,
	row: TaskRow,
	lookup: OrgLookup,
	dependentTasks: TaskLink[]
): BugDetails {
	const d = wire.details ?? {};
	return {
		report: {
			whatHappened: d.what_happened || wire.body_markdown || '',
			expected: d.expected ?? null,
			steps: d.steps ?? null,
			environment: d.environment ?? null,
			reported: {
				severity: row.severity,
				priority: row.priority,
				at: row.createdAt,
				by: row.reporter
			}
		},
		severityConfirmed: Boolean(d.severity_confirmed),
		suggestedVerifier: d.suggested_verifier_id
			? mapEmployeeRef(d.suggested_verifier_id, lookup.membersById)
			: null,
		suggestedTriager: d.suggested_triager_id
			? mapEmployeeRef(d.suggested_triager_id, lookup.membersById)
			: null,
		fixed: null,
		verifications: [],
		closedReason: d.closed_reason ?? null,
		duplicateOf: null,
		fixTasks: dependentTasks
	};
}

function mapRequestDetails(wire: WireTaskView): RequestDetails {
	const d = wire.details ?? {};
	const src = d.routing_source;
	const routingSource = src === 'person' || src === 'rule' || src === 'copilot' ? src : null;
	return {
		text: d.request_text || wire.body_markdown || '',
		routeReason: d.route_reason ?? null,
		routingSource,
		outcome: null,
		declineReason: d.closed_reason ?? null,
		mergedInto: null,
		created: []
	};
}

/** Output's outcome: the closing summary, else a free-text resolution attributed to the move that set it. */
function mapCompletion(
	inspect: WireTaskInspect,
	lookup: OrgLookup,
	updatedAt: string
): TaskDetail['completion'] {
	const { final_summary: raw, resolution: text } = inspect.task;
	if (raw != null) {
		// Wire `TaskFinalSummaryWire` (crates/org-proto/src/tasks/records.rs): all four fields are
		// required. A malformed summary is dropped, never shown half-filled.
		const s = reqStrs(asRec(raw) ?? {}, ['text', 'at', 'by_kind', 'by_id']);
		if (!s) return null;
		return { text: s.text, at: s.at, by: mapEmployeeRef(s.by_id, lookup.membersById, s.by_kind) };
	}
	if (!text?.trim() || mapResolution(text)) return null;
	const set = inspect.history?.findLast((e) => e.change?.resolution === text);
	return {
		text,
		at: set?.occurred_at ?? updatedAt,
		by: mapEmployeeRef(
			set?.actor_id ?? inspect.task.updated_by_id,
			lookup.membersById,
			set?.actor_kind ?? inspect.task.updated_by_kind
		)
	};
}

export function mapTaskDetail(
	inspect: WireTaskInspect,
	lookup: OrgLookup,
	viewer: Viewer
): TaskDetail {
	const steps = mapChecklistSteps(inspect.checklist, lookup);
	const requiredLeft = steps.filter((s) => s.required && !s.done).length;
	const row = mapTaskRow(inspect.task, lookup, requiredLeft);
	row.checklist = {
		done: steps.filter((s) => s.done).length,
		total: steps.length,
		requiredLeft
	};
	const latestUpdate: Attribution = {
		at: row.updatedAt,
		by: mapEmployeeRef(
			inspect.task.updated_by_id ?? inspect.task.created_by_id,
			lookup.membersById,
			inspect.task.updated_by_kind ?? inspect.task.created_by_kind
		)
	};
	const dependsOn = (inspect.depends_on_tasks ?? []).map(mapTaskLink);
	const dependents = (inspect.dependent_tasks ?? []).map(mapTaskLink);
	const canEdit = Boolean(viewer.employee);
	const run = decodeTaskRun(inspect.run, lookup.membersById, row.status);
	return {
		...row,
		description: inspect.task.body_markdown ?? '',
		labels: [...new Set(asStrList(inspect.task.labels))],
		feature: null,
		milestone: null,
		resolution: mapResolution(inspect.task.resolution),
		latestUpdate,
		steps,
		comments: mapComments(inspect.comments, lookup),
		attachments: decodeAttachmentMetaList(inspect.attachments),
		activity: mapActivity(inspect.history, row.type, lookup),
		output: mapOutputFiles(inspect.task),
		completion: mapCompletion(inspect, lookup, row.updatedAt),
		fixes: dependsOn.filter((t) => t.type === 'bug'),
		relatesTo: [...dependsOn.filter((t) => t.type !== 'bug'), ...dependents],
		repositories: [],
		why: [],
		time: mapTaskTime(row, inspect.history),
		...(row.type === 'bug' ? { bug: mapBugDetails(inspect.task, row, lookup, dependents) } : {}),
		...(row.type === 'request' ? { request: mapRequestDetails(inspect.task) } : {}),
		...(run ? { run } : {}),
		can: {
			edit: canEdit,
			triage: canEdit,
			verify: canEdit,
			approve: false,
			approveReason: 'Request approval workflow is not served on this office yet.'
		}
	};
}

export function mapPrivateNote(wire: WirePrivateNote, lookup: OrgLookup): PrivateNote {
	return {
		id: wire.id,
		author: mapEmployeeRef(wire.author_id, lookup.membersById),
		body: wire.body_markdown,
		createdAt: wire.created_at,
		updatedAt: wire.updated_at,
		revision: wire.revision,
		mine: wire.editable
	};
}
