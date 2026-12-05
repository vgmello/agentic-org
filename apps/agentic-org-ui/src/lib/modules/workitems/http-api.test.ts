import { describe, expect, it, vi } from 'vitest';
import { ChecklistWriteRefusal } from './checklist-write-refusal';
import type { OrgSnapshot } from '$lib/proto';
import type { GatewayHttpTransport, GatewayReply } from '$lib/platform/http/gateway-errors';
import { createHttpWorkItemsApi } from './http-api';

const UUID_V7_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

const SAMPLE_SNAPSHOT: OrgSnapshot = {
	position: { epoch: 1, seq: 1 },
	teams: [
		{ id: 'team-1', name: 'Platform', slug: 'platform', version: 1 },
		{ id: 'team-2', name: 'Design', slug: 'design', owner_team_id: 'team-1', version: 1 }
	],
	members: [
		{
			id: 'emp-1',
			kind: 'person',
			name: 'Alex Kim',
			home_team_id: 'team-1',
			owner: true,
			version: 1
		},
		{
			id: 'emp-2',
			kind: 'agent',
			name: 'Kai',
			home_team_id: 'team-1',
			agent: {
				role: 'Backend Engineer',
				title: 'Staff Engineer',
				runtime: 'codex',
				messaging_name: 'kai',
				status: 'active'
			},
			version: 1
		},
		{
			id: 'emp-3',
			kind: 'agent',
			name: 'Former Bot',
			home_team_id: 'team-1',
			agent: {
				role: 'Archived',
				title: 'Old',
				runtime: 'codex',
				messaging_name: 'old',
				status: 'offboarded'
			},
			version: 1
		}
	],
	project_teams: []
};

const SAMPLE_PROJECTS = [
	{ id: 'proj-1', number: 1, name: 'Core Platform', owner_team_id: 'team-1', archived: false }
];

// Office history changes, shaped as the office writes them (org-office tasks/features/*.rs).
const HISTORY: [Record<string, unknown>, string, string, string?][] = [
	[{ type: 'created', known_facts: {} }, 'created', 'created this task'],
	[
		{
			type: 'task_updated',
			fields: ['title', 'body_markdown', 'labels'],
			rank_order: 1,
			labels: []
		},
		'edited',
		'changed the title, description and labels'
	],
	[
		{ type: 'task_updated', fields: ['attachments'], added_attachment_ids: ['a-1'] },
		'edited',
		'attached a file'
	],
	[
		{
			type: 'status_changed',
			from: 'todo',
			to: 'blocked',
			blocked_reason: 'Waiting on keys',
			note: null
		},
		'status',
		'moved it from To do to Blocked',
		'Waiting on keys'
	],
	[
		{ type: 'status_changed', from: 'blocked', to: 'done', blocked_reason: null, note: 'Shipped' },
		'status',
		'moved it from Blocked to Done',
		'Shipped'
	],
	[{ type: 'status_changed', to: 'done' }, 'status', 'moved it to Done'],
	[{ type: 'status_changed', from: 'todo' }, 'status', 'changed its status'],
	[{ type: 'status_changed' }, 'status', 'changed its status'],
	[
		{
			type: 'assignment_changed',
			from: { assigned_team_id: null, assignee_id: null },
			to: { assigned_team_id: 'team-1', assignee_id: 'emp-2' }
		},
		'assigned',
		'assigned it to Platform · Kai'
	],
	[
		{
			type: 'assignment_changed',
			from: { assigned_team_id: 'team-1', assignee_id: 'emp-2' },
			to: { assigned_team_id: null, assignee_id: 'gone' }
		},
		'assigned',
		'assigned it to a former member'
	],
	[
		{
			type: 'assignment_changed',
			from: { assigned_team_id: 'team-1', assignee_id: null },
			to: { assigned_team_id: null, assignee_id: null }
		},
		'assigned',
		'unassigned it'
	],
	[{ type: 'comment_added', comment_id: 'c-1' }, 'comment', 'posted a shared comment'],
	[{ type: 'watcher_added', employee_id: 'emp-1' }, 'watched', 'started watching'],
	[{ type: 'watcher_removed', employee_id: 'emp-1' }, 'watched', 'stopped watching'],
	[
		{ type: 'dependency_added', depends_on_task_id: 'x', depends_on_key: 'T-A3' },
		'linked',
		'linked T-A3 as a prerequisite'
	],
	[
		{ type: 'dependency_removed', depends_on_task_id: 'x', depends_on_key: 'T-A3' },
		'linked',
		'removed the prerequisite T-A3'
	],
	[
		{
			type: 'checklist_step_added',
			step_id: 's',
			section: 'main',
			index: 1,
			text: 'Run',
			required: true
		},
		'step',
		'added a checklist step'
	],
	[{ type: 'checklist_step_added', count: 2, steps: [] }, 'step', 'added 2 checklist steps'],
	[
		{
			type: 'checklist_step_checked',
			step_id: 's',
			section: 'main',
			index: 1,
			text: 'Run',
			done: true
		},
		'step',
		"checked 'Run'"
	],
	[
		{
			type: 'checklist_step_checked',
			step_id: 's',
			section: 'main',
			index: 1,
			text: 'Run',
			done: false
		},
		'step',
		"unchecked 'Run'"
	],
	[
		{ type: 'checklist_step_checked', count: 3, steps: [], done: true },
		'step',
		'checked 3 checklist steps'
	],
	[
		{ type: 'checklist_step_edited', step_id: 's', fields: ['text'], text: 'Run' },
		'step',
		'edited a checklist step'
	],
	[
		{ type: 'checklist_step_removed', step_id: 's', text: 'Run' },
		'step',
		'removed a checklist step'
	],
	[{ type: 'checklist_step_moved', step_id: 's', index: 2 }, 'step', 'reordered a checklist step'],
	[{ type: 'final_summary_set', final_summary: 'Done.' }, 'summary', 'recorded the outcome'],
	[
		{
			type: 'task_repository_branch_recorded',
			repository_id: 'r',
			branch: 'kai/t-a1',
			integrated_commit: null
		},
		'branch',
		'recorded branch kai/t-a1'
	],
	[{ type: 'shiny_future_event' }, 'unknown', 'made a shiny future event change']
];

const SAMPLE_TASK_WIRE = {
	id: '0193a5c0-0000-7000-8000-000000000099',
	key: 'T-A1',
	revision: 2,
	team_id: 'team-1',
	assigned_team_id: 'team-1',
	project_id: 'proj-1',
	type: 'task',
	title: 'Wire live task views',
	status: 'in_progress',
	assignee_id: 'emp-2',
	body_markdown: 'Connect Work UI to live gateway routes.',
	priority: 'high',
	effort: 3,
	severity: null,
	resolution: null,
	blocked_reason: null,
	created_at: '2026-11-25T10:00:00.000Z',
	created_by_kind: 'person',
	created_by_id: 'emp-1',
	updated_at: '2026-11-25T11:00:00.000Z',
	updated_by_kind: 'person',
	updated_by_id: 'emp-1',
	checklist_total: 2,
	checklist_done: 1
};

function ok(result: Record<string, unknown>): GatewayReply {
	return { status: 200, body: { api_version: 1, result } };
}

function makeApi(
	readImpl: (path: string) => Promise<GatewayReply>,
	submitImpl: (path: string, body: unknown) => Promise<GatewayReply>
) {
	const read = vi.fn(readImpl);
	const submit = vi.fn(submitImpl);
	const http: GatewayHttpTransport = { read, submit };
	let seq = 1;
	const newId = () => `0193a5c0-0000-7000-8000-${String(seq++).padStart(12, '0')}`;
	const api = createHttpWorkItemsApi({
		http,
		orgApi: {
			view: vi.fn(async () => ({
				position: { epoch: 1, seq: 1 },
				snapshot: SAMPLE_SNAPSHOT,
				sample: false
			}))
		},
		viewerContext: () => ({ employeeId: 'emp-1', isAdmin: true }),
		newId
	});
	return { api, read, submit };
}

describe('createHttpWorkItemsApi', () => {
	it('loads queue rows, project numbers, teams, and viewer context', async () => {
		const { api, read } = makeApi(
			async (path) => {
				if (path.includes('/projects')) return ok({ projects: SAMPLE_PROJECTS });
				if (path.includes('/tasks')) return ok({ tasks: [SAMPLE_TASK_WIRE], total: 1 });
				return { status: 404, body: {} };
			},
			async () => ok({})
		);

		const queue = await api.queue('org-1', { kind: 'project', projectId: 'proj-1' });
		expect(read).toHaveBeenCalledWith('/api/v1/organizations/org-1/tasks?project_id=proj-1');
		expect(queue.viewer).toEqual({
			employee: { id: 'emp-1', name: 'Alex Kim', kind: 'person' },
			teamIds: ['team-1'],
			owner: true
		});
		expect(queue.needsMeSources).toEqual([]);
		expect(queue.rows).toHaveLength(1);
		expect(queue.rows[0]).toMatchObject({
			id: SAMPLE_TASK_WIRE.id,
			ref: 'T-A1',
			revision: 2,
			type: 'task',
			title: 'Wire live task views',
			status: 'in_progress',
			priority: 'high',
			project: { id: 'proj-1', name: 'Core Platform', number: 1 },
			team: { id: 'team-1', name: 'Platform' },
			assignee: { id: 'emp-2', name: 'Kai', kind: 'agent' },
			reporter: { id: 'emp-1', name: 'Alex Kim', kind: 'person' },
			checklist: { done: 1, total: 2, requiredLeft: 0 }
		});
	});

	it('builds choices excluding offboarded members with hierarchical team paths', async () => {
		const { api } = makeApi(
			async (path) => (path.includes('/projects') ? ok({ projects: SAMPLE_PROJECTS }) : ok({})),
			async () => ok({})
		);

		const choices = await api.choices('org-1');
		expect(choices.organizationName).toBe('Platform');
		expect(choices.teams).toEqual([
			{ id: 'team-1', name: 'Platform', path: 'Platform' },
			{ id: 'team-2', name: 'Design', path: 'Platform › Design' }
		]);
		expect(choices.employees.map((e) => e.id)).toEqual(['emp-1', 'emp-2']);
		expect(choices.projects).toEqual([
			{
				id: 'proj-1',
				name: 'Core Platform',
				number: 1,
				ownerTeam: { id: 'team-1', name: 'Platform' },
				archived: false
			}
		]);
	});

	it('replays the same canonical task and command IDs with staged attachments after lost or unreadable create replies', async () => {
		let requests = 0;
		const { api, submit } = makeApi(
			async () => ok({}),
			async (_path, body) => {
				if (requests++ === 0) throw new Error('Connection closed');
				if (requests === 2) return ok({});
				const b = body as Record<string, unknown>;
				return ok({
					task: { ...SAMPLE_TASK_WIRE, id: b.task_id, key: 'T-A2', title: b.title }
				});
			}
		);

		const draft = {
			operationId: '0193a5c0-0000-7000-8000-0000000000a1',
			attachmentIds: ['0193a5c0-0000-7000-8000-000000000081'],
			type: 'task',
			title: 'Ship work composer',
			description: 'Smart composer details',
			projectId: 'proj-1',
			teamId: 'team-1',
			assignedTeamId: 'team-1',
			assigneeId: 'emp-2',
			priority: 'urgent',
			severity: null,
			labels: ['backend', 'model:gpt-5']
		} as const satisfies Parameters<typeof api.create>[1];
		await expect(api.create('org-1', draft)).rejects.toMatchObject({ code: 'unavailable' });
		await expect(api.create('org-1', draft)).rejects.toMatchObject({
			code: 'unavailable',
			message: 'The created work item could not be read.'
		});
		const created = await api.create('org-1', draft);
		expect(submit.mock.calls[1]).toEqual(submit.mock.calls[0]);
		expect(submit.mock.calls[2]).toEqual(submit.mock.calls[0]);
		expect(created.ref).toBe('T-A2');
		const [path, payload] = submit.mock.calls[0] as [string, Record<string, unknown>];
		expect(path).toBe('/api/v1/organizations/org-1/tasks');
		expect(payload.command_id).toMatch(UUID_V7_RE);
		expect(payload.task_id).toMatch(UUID_V7_RE);
		expect(payload.project_id).toBe('proj-1');
		expect(payload.priority).toBe('urgent');
		expect(payload.attachment_ids).toEqual(['0193a5c0-0000-7000-8000-000000000081']);
		expect(payload.labels).toEqual(['backend', 'model:gpt-5']);
	});

	it('replaces the whole label set at the expected revision with a fresh command ID', async () => {
		const { api, submit } = makeApi(
			async () => ok({}),
			async () => ok({})
		);
		await api.setLabels('org-1', 'task-1', { labels: ['effort:high'], expectedRevision: 4 });
		await api.setLabels('org-1', 'task-1', { labels: [], expectedRevision: 5 });
		const [[path, first], [, second]] = submit.mock.calls as [string, Record<string, unknown>][];
		expect(path).toBe('/api/v1/organizations/org-1/tasks/update');
		expect(first).toEqual({
			command_id: expect.stringMatching(UUID_V7_RE),
			task: 'task-1',
			expected_revision: 4,
			labels: ['effort:high']
		});
		expect(second).toMatchObject({ expected_revision: 5, labels: [] });
		expect(second.command_id).not.toBe(first.command_id);
	});

	it('exposes an unavailable upload only for the exact submitted ID and structured Work refusal', async () => {
		const upload = '0193a5c0-0000-7000-8000-000000000081';
		const { api } = makeApi(
			async () => ok({}),
			vi
				.fn()
				.mockResolvedValueOnce({
					status: 404,
					body: { error: { code: 'not_found', message: 'Not found.' } }
				})
				.mockResolvedValueOnce({
					status: 404,
					body: {
						error: {
							code: 'not_found',
							message: 'Attachment unavailable.',
							field: 'attachment_ids',
							rule: 'attachment_source_unavailable',
							hint: '0193a5c0-0000-7000-8000-000000000082'
						}
					}
				})
				.mockResolvedValueOnce({
					status: 404,
					body: {
						error: {
							code: 'not_found',
							message: 'Attachment unavailable.',
							field: 'attachment_ids',
							rule: 'attachment_source_unavailable',
							hint: upload
						}
					}
				})
		);
		const comment = {
			operationId: '0193a5c0-0000-7000-8000-0000000000a2',
			attachmentIds: [upload]
		};
		await expect(api.comment('org-1', 'T-A1', 'Keep this', comment)).rejects.not.toHaveProperty(
			'unavailableAttachmentId'
		);
		await expect(api.comment('org-1', 'T-A1', 'Keep this', comment)).rejects.not.toHaveProperty(
			'unavailableAttachmentId'
		);
		await expect(
			api.addToExisting('org-1', 'T-A1', { ...comment, text: 'Keep this' })
		).rejects.toMatchObject({
			code: 'not_found',
			unavailableAttachmentId: upload
		});
	});

	it('inspects a task with checklist, comments, attachments, and history', async () => {
		const attachment = {
			id: '0193a5c0-0000-7000-8000-000000000082',
			filename: 'receipt.pdf',
			mime_type: 'application/pdf',
			byte_count: 100
		};
		const { api } = makeApi(
			async (path) => {
				if (path.includes('/projects')) return ok({ projects: SAMPLE_PROJECTS });
				return ok({
					task: { ...SAMPLE_TASK_WIRE, labels: ['backend', 'effort:high'] },
					attachments: [attachment, attachment, { id: 'invalid' }],
					checklist: [
						{
							id: 'step-1',
							position: 0,
							text: 'Run tests',
							required: true,
							done: false,
							revision: 1
						}
					],
					comments: [
						{
							id: 'c-1',
							position: 0,
							author_id: 'emp-2',
							created_at: '2026-11-25T10:30:00.000Z',
							body_markdown: 'Working on it.',
							attachments: [{ ...attachment, id: '0193a5c0-0000-7000-8000-000000000083' }]
						}
					],
					history: HISTORY.map(([change], i) => ({
						task_id: SAMPLE_TASK_WIRE.id,
						revision: i + 1,
						occurred_at: '2026-11-25T11:00:00.000Z',
						actor_kind: 'employee',
						actor_id: 'emp-1',
						change
					}))
				});
			},
			async () => ok({})
		);

		const detail = await api.task('org-1', 'T-A1');
		expect(detail.steps).toHaveLength(1);
		expect(detail.labels).toEqual(['backend', 'effort:high']);
		expect(detail.attachments?.map((file) => file.id)).toEqual([attachment.id]);
		expect(detail.comments[0].attachments?.[0]).toMatchObject({
			id: '0193a5c0-0000-7000-8000-000000000083',
			filename: 'receipt.pdf'
		});
		expect(detail.checklist).toEqual({ done: 0, total: 1, requiredLeft: 1 });
		expect(detail.comments[0]).toMatchObject({
			author: { id: 'emp-2', name: 'Kai', kind: 'agent' },
			body: 'Working on it.'
		});
		// Newest first: revision order reversed.
		expect(detail.activity.map(({ kind, text, note }) => [kind, text, note])).toEqual(
			HISTORY.map(([, kind, text, note]) => [kind, text, note]).reverse()
		);
	});

	it('preserves a definitive checklist refusal only for a matching typed Office response', async () => {
		const refusal = { code: 'too_large', message: 'checklist step text exceeds 200 characters' };
		const read = async () => ok({});
		const check = (status: number, body: unknown) =>
			makeApi(read, async () => ({ status, body })).api.addSteps('org-1', 'T-A1', ['Overlong']);
		await expect(check(413, { error: refusal })).rejects.toMatchObject({
			message: refusal.message,
			code: refusal.code
		});
		await expect(check(413, { error: refusal })).rejects.toBeInstanceOf(ChecklistWriteRefusal);
		await expect(check(503, { error: refusal })).rejects.not.toBeInstanceOf(ChecklistWriteRefusal);
		await expect(check(413, {})).rejects.not.toBeInstanceOf(ChecklistWriteRefusal);
	});

	it('supports mutations (status, assign, checklist, comments, private notes) and fails closed on unserved endpoints', async () => {
		const noteWire = {
			id: '0193a5c0-0000-7000-8000-000000000050',
			task_id: SAMPLE_TASK_WIRE.id,
			author_id: 'emp-1',
			revision: 1,
			body_markdown: 'Private scratchpad',
			created_at: '2026-11-25T12:00:00.000Z',
			updated_at: '2026-11-25T12:00:00.000Z',
			editable: true
		};
		const { api, submit } = makeApi(
			async (path) => {
				if (path.includes('/projects')) return ok({ projects: SAMPLE_PROJECTS });
				if (path.endsWith('/notes')) return ok({ task_id: SAMPLE_TASK_WIRE.id, notes: [noteWire] });
				return ok({});
			},
			async (path) => {
				if (path.endsWith('/notes/add')) return ok({ note: noteWire });
				return ok({ task: SAMPLE_TASK_WIRE });
			}
		);

		await api.setStatus('org-1', 'T-A1', {
			status: 'blocked',
			blockedReason: 'Waiting on review',
			expectedRevision: 2
		});
		await api.assign('org-1', 'T-A1', {
			assignedTeamId: null,
			assigneeId: 'emp-2',
			expectedRevision: 3
		});
		await api.addSteps('org-1', 'T-A1', ['Check mobile']);
		await api.comment('org-1', 'T-A1', 'Ready to test');
		const feed = await api.notes('org-1', 'T-A1');
		expect(feed.canWrite).toBe(true);
		expect(feed.notes[0]).toMatchObject({ body: 'Private scratchpad', mine: true });
		const added = await api.addNote('org-1', 'T-A1', {
			body: 'Private scratchpad',
			operationId: '0193a5c0-0000-7000-8000-0000000000a3'
		});
		expect(added.id).toBe(noteWire.id);

		expect(submit.mock.calls.map((c) => c[0])).toEqual([
			'/api/v1/organizations/org-1/tasks/transition',
			'/api/v1/organizations/org-1/tasks/assign',
			'/api/v1/organizations/org-1/tasks/checklist/add',
			'/api/v1/organizations/org-1/tasks/comment',
			'/api/v1/organizations/org-1/tasks/notes/add'
		]);

		await expect(api.cost('org-1', 'T-A1')).rejects.toMatchObject({
			source: 'api',
			code: 'unavailable'
		});
		await expect(api.whyChoices('org-1', 'T-A1')).rejects.toMatchObject({
			source: 'api',
			code: 'unavailable'
		});
	});
});
