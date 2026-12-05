import type { AppError } from '$lib/proto';
import { unwrapGatewayResult, type GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import { unavailableCall } from '$lib/platform/unavailable-api';
import { newUuidV7 } from '$lib/platform/http/clock';
import { readOperationId } from '$lib/platform/http/wire';
import type { OrgApi } from '$lib/modules/organization/api';
import { isOpen, normalizeRef } from './present';
import { buildChoices, buildViewer, mapTaskDetail, mapTaskLink, mapTaskRow } from './wire-map';
import {
	buildClosePayload,
	buildCreateBody,
	isWireTaskView,
	type PendingIds
} from './http-api-payloads';
import { createWorkItemNotesHandlers } from './http-api-notes';
import { createWorkItemTransport, orgBase } from './http-api-transport';
import type { WorkItemsApi } from './api';
import type {
	AssignmentChange,
	Choices,
	FixHow,
	NewTask,
	Priority,
	Severity,
	TaskDetail,
	TaskLink,
	TaskRow,
	WorkQueue,
	WorkScope
} from './types';

/**
 * Production HTTP adapter for `/api/v1/organizations/{org}/tasks*` and private task notes.
 * Unserved endpoints (cost/budget, why links, request approval/merge) fail closed via `unavailableCall`.
 */
export function createHttpWorkItemsApi({
	http,
	orgApi,
	viewerContext,
	newId = newUuidV7
}: {
	http: GatewayHttpTransport;
	orgApi: Pick<OrgApi, 'view'>;
	viewerContext: (organizationId: string) => { employeeId?: string; isAdmin: boolean } | undefined;
	newId?: () => string;
}): WorkItemsApi {
	const pendingOps = new Map<string, PendingIds>();

	function resolveIds(operationId: string): PendingIds {
		const existing = pendingOps.get(operationId);
		if (existing) return existing;
		const created: PendingIds = {
			commandId: readOperationId(operationId),
			entityId: newId()
		};
		pendingOps.set(operationId, created);
		return created;
	}

	const { readJson, postJson, loadLookup, readTasks, inspectRaw } = createWorkItemTransport(
		http,
		orgApi
	);

	const notesHandlers = createWorkItemNotesHandlers({
		orgBase,
		readJson,
		postJson,
		loadLookup,
		resolveIds,
		clearPendingOp: (opId) => pendingOps.delete(opId),
		viewerContext
	});

	return Object.freeze<WorkItemsApi>({
		async queue(
			organizationId: string,
			scope: WorkScope,
			signal?: AbortSignal
		): Promise<WorkQueue> {
			const params = new URLSearchParams();
			if (scope.kind === 'project') params.set('project_id', scope.projectId);
			const [tasks, { lookup }] = await Promise.all([
				readTasks(organizationId, params, signal),
				loadLookup(organizationId, signal)
			]);
			return {
				rows: tasks.map((t) => mapTaskRow(t, lookup)),
				viewer: buildViewer(lookup, viewerContext(organizationId)),
				needsMeSources: []
			};
		},

		async task(organizationId: string, ref: string, signal?: AbortSignal): Promise<TaskDetail> {
			const [inspect, { lookup }] = await Promise.all([
				inspectRaw(organizationId, ref, signal),
				loadLookup(organizationId, signal)
			]);
			return mapTaskDetail(inspect, lookup, buildViewer(lookup, viewerContext(organizationId)));
		},

		async choices(organizationId: string, signal?: AbortSignal): Promise<Choices> {
			const { lookup, projects } = await loadLookup(organizationId, signal);
			return buildChoices(lookup, projects);
		},

		async similar(organizationId, query, signal): Promise<TaskRow[]> {
			const params = new URLSearchParams({ type: query.type, q: query.text, limit: '3' });
			if (query.projectId) params.set('project_id', query.projectId);
			else if (query.teamId) params.set('team_id', query.teamId);
			const [tasks, { lookup }] = await Promise.all([
				readTasks(organizationId, params, signal),
				loadLookup(organizationId, signal)
			]);
			return tasks
				.map((t) => mapTaskRow(t, lookup))
				.filter((r) => isOpen(r.status))
				.slice(0, 3);
		},

		async lookup(organizationId: string, ref: string): Promise<TaskLink> {
			const inspect = await inspectRaw(organizationId, normalizeRef(ref));
			return mapTaskLink({
				id: inspect.task.id,
				key: inspect.task.key,
				title: inspect.task.title,
				type: inspect.task.type,
				status: inspect.task.status
			});
		},

		async create(organizationId: string, draft: NewTask): Promise<{ id: string; ref: string }> {
			const ids = resolveIds(draft.operationId);
			const res = await postJson(
				`${orgBase(organizationId)}/tasks`,
				buildCreateBody(draft, ids),
				'The work item could not be created.'
			);
			if (!isWireTaskView(res.task)) {
				throw {
					source: 'api',
					code: 'unavailable',
					message: 'The created work item could not be read.'
				} satisfies AppError;
			}
			pendingOps.delete(draft.operationId);
			return { id: res.task.id, ref: res.task.key };
		},

		createOperation: unavailableCall,

		async addToExisting(organizationId, taskId, change): Promise<{ ref: string }> {
			const ids = resolveIds(change.operationId);
			const res = await postJson(
				`${orgBase(organizationId)}/tasks/comment`,
				{
					command_id: ids.commandId,
					task: taskId,
					comment_id: ids.entityId,
					body_markdown: change.text,
					...(change.attachmentIds?.length ? { attachment_ids: change.attachmentIds } : {})
				},
				'Could not add to the existing work item.'
			);
			pendingOps.delete(change.operationId);
			const key = isWireTaskView(res.task) ? res.task.key : taskId;
			return { ref: key };
		},

		async setStatus(organizationId, taskId, change): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/transition`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					status: change.status,
					...(change.blockedReason ? { blocked_reason: change.blockedReason } : {})
				},
				'Could not change status.'
			);
		},

		async setPriority(organizationId, taskId, change): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/update`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					priority: change.priority
				},
				'Could not update priority.'
			);
		},

		async setLabels(organizationId, taskId, change): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/update`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					labels: change.labels
				},
				'Could not update labels.'
			);
		},

		async edit(organizationId, taskId, change): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/update`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					title: change.title,
					body_markdown: change.description
				},
				'Could not save changes.'
			);
		},

		async assign(organizationId, taskId, change: AssignmentChange): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/assign`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					assigned_team_id: change.assignedTeamId,
					assignee_id: change.assigneeId
				},
				'Could not update assignment.'
			);
		},

		async triage(
			organizationId,
			taskId,
			change: AssignmentChange & { severity: Severity | null; priority: Priority }
		): Promise<void> {
			const updated = await postJson(
				`${orgBase(organizationId)}/tasks/update`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					priority: change.priority,
					severity: change.severity
				},
				'Could not triage bug.'
			);
			const nextRev = isWireTaskView(updated.task)
				? updated.task.revision
				: change.expectedRevision + 1;
			await postJson(
				`${orgBase(organizationId)}/tasks/assign`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: nextRev,
					assigned_team_id: change.assignedTeamId,
					assignee_id: change.assigneeId
				},
				'Could not update assignment during triage.'
			);
		},

		async addSteps(organizationId, taskId, texts): Promise<void> {
			for (const text of texts) {
				await postJson(
					`${orgBase(organizationId)}/tasks/checklist/add`,
					{
						command_id: newId(),
						task: taskId,
						step_id: newId(),
						text,
						required: false
					},
					'Could not add checklist step.',
					'checklist-add'
				);
			}
		},

		async setStep(organizationId, taskId, stepId, change): Promise<void> {
			if (change.done !== undefined) {
				await postJson(
					`${orgBase(organizationId)}/tasks/checklist/check`,
					{
						command_id: newId(),
						task: taskId,
						step_id: stepId,
						done: change.done
					},
					'Could not update checklist step.'
				);
			}
			if (change.required !== undefined) {
				await postJson(
					`${orgBase(organizationId)}/tasks/checklist/edit`,
					{
						command_id: newId(),
						task: taskId,
						step_id: stepId,
						required: change.required
					},
					'Could not update checklist step.'
				);
			}
		},

		async moveStep(organizationId, taskId, stepId, toIndex): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/checklist/move`,
				{
					command_id: newId(),
					task: taskId,
					step_id: stepId,
					position: toIndex
				},
				'Could not reorder checklist step.'
			);
		},

		async removeStep(organizationId, taskId, stepId): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/checklist/remove`,
				{
					command_id: newId(),
					task: taskId,
					step_id: stepId
				},
				'Could not remove checklist step.'
			);
		},

		async comment(organizationId, taskId, body, options): Promise<void> {
			const ids = options ? resolveIds(options.operationId) : undefined;
			await postJson(
				`${orgBase(organizationId)}/tasks/comment`,
				{
					command_id: ids?.commandId ?? newId(),
					task: taskId,
					comment_id: ids?.entityId ?? newId(),
					body_markdown: body,
					...(options?.attachmentIds.length ? { attachment_ids: options.attachmentIds } : {})
				},
				'Could not post comment.'
			);
			if (options) pendingOps.delete(options.operationId);
		},

		...notesHandlers,

		async markFixed(
			organizationId,
			taskId,
			change: { how: FixHow; note: string; expectedRevision: number }
		): Promise<void> {
			const prefix =
				change.how.kind === 'task'
					? `Marked as fixed via ${change.how.taskRef}.`
					: change.how.kind === 'commit'
						? `Marked as fixed in commit ${change.how.commit}.`
						: 'Marked as fixed.';
			const body = change.note.trim() ? `${prefix}\n\n${change.note.trim()}` : prefix;
			await postJson(
				`${orgBase(organizationId)}/tasks/comment`,
				{
					command_id: newId(),
					task: taskId,
					comment_id: newId(),
					body_markdown: body
				},
				'Could not record fix.'
			);
		},

		async verify(organizationId, taskId, change): Promise<void> {
			const isFixed = change.result === 'fixed';
			await postJson(
				`${orgBase(organizationId)}/tasks/transition`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					status: isFixed ? 'done' : 'todo',
					...(isFixed ? { resolution: 'fixed' } : {}),
					...(change.note.trim() ? { note: change.note.trim() } : {})
				},
				'Could not record verification.'
			);
		},

		async close(organizationId, taskId, change): Promise<void> {
			const payload = buildClosePayload(change);
			await postJson(
				`${orgBase(organizationId)}/tasks/transition`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					...payload
				},
				'Could not close work item.'
			);
		},

		async reopen(organizationId, taskId, change): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/transition`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					status: 'todo',
					note: change.note
				},
				'Could not reopen work item.'
			);
		},

		async decline(organizationId, taskId, change): Promise<void> {
			await postJson(
				`${orgBase(organizationId)}/tasks/transition`,
				{
					command_id: newId(),
					task: taskId,
					expected_revision: change.expectedRevision,
					status: 'cancelled',
					resolution: 'cancelled',
					note: change.reason
				},
				'Could not decline request.'
			);
		},

		approve: unavailableCall,
		askForChanges: unavailableCall,
		merge: unavailableCall,
		whyChoices: unavailableCall,
		linkWhy: unavailableCall,
		// Loaded on use so the cost decoder stays out of the shell's first paint.
		cost: async (organizationId, taskId, signal) =>
			(await import('./http-api-cost')).createTaskCostRead(http, unwrapGatewayResult)(
				organizationId,
				taskId,
				signal
			),
		setBudget: unavailableCall,
		budgetAction: unavailableCall,
		budgetOperation: unavailableCall
	});
}
