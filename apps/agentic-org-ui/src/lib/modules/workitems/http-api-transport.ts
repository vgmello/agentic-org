import type { AppError } from '$lib/proto';
import { asRec, asStr } from '$lib/platform/http/decode';
import type { OrgApi } from '$lib/modules/organization/api';
import {
	gatewayStatusCode,
	readGatewayAppError,
	unwrapGatewayResult,
	type GatewayHttpTransport,
	type GatewayReply
} from '$lib/platform/http/gateway-errors';
import { inferTaskField, isWireProject, isWireTaskView } from './http-api-payloads';
import { buildOrgLookup, type OrgLookup } from './wire-map';
import type { WireProject, WireTaskInspect, WireTaskView } from './wire-types';

import { ChecklistWriteRefusal } from './checklist-write-refusal';

const CHECKLIST_REFUSAL_STATUS: Partial<Record<string, number>> = {
	invalid_request: 400,
	not_authorized: 403,
	not_found: 404,
	already_exists: 409,
	conflict: 409,
	expired: 410,
	too_large: 413
};

export function orgBase(orgId: string): string {
	return `/api/v1/organizations/${encodeURIComponent(orgId)}`;
}

export function createWorkItemTransport(http: GatewayHttpTransport, orgApi: Pick<OrgApi, 'view'>) {
	async function readJson(
		path: string,
		fallbackMessage: string,
		signal?: AbortSignal
	): Promise<Record<string, unknown>> {
		let reply: GatewayReply;
		try {
			reply = await (signal ? http.read(path, signal) : http.read(path));
		} catch (err) {
			if (signal?.aborted) throw err;
			throw { source: 'api', code: 'unavailable', message: fallbackMessage } satisfies AppError;
		}
		return unwrapGatewayResult(reply, fallbackMessage);
	}

	async function postJson(
		path: string,
		body: Record<string, unknown>,
		fallbackMessage: string,
		op?: 'checklist-add'
	): Promise<Record<string, unknown>> {
		let reply: GatewayReply;
		try {
			reply = await http.submit(path, body);
		} catch {
			throw { source: 'api', code: 'unavailable', message: fallbackMessage } satisfies AppError;
		}
		if (reply.status !== 200) {
			const err = readGatewayAppError(reply.body, gatewayStatusCode(reply.status), fallbackMessage);
			const detail = asRec(asRec(reply.body)?.error);
			if (
				op === 'checklist-add' &&
				err.source === 'api' &&
				detail?.code === err.code &&
				asStr(detail?.message)?.trim() &&
				CHECKLIST_REFUSAL_STATUS[err.code] === reply.status
			) {
				throw new ChecklistWriteRefusal(err.code, err.message);
			}
			const uploadId = asStr(detail?.hint);
			if (
				reply.status === 404 &&
				detail?.code === 'not_found' &&
				detail.field === 'attachment_ids' &&
				detail.rule === 'attachment_source_unavailable' &&
				uploadId &&
				Array.isArray(body.attachment_ids) &&
				body.attachment_ids.includes(uploadId)
			) {
				throw { ...err, unavailableAttachmentId: uploadId };
			}
			const field = inferTaskField(err);
			throw field ? { ...err, field } : err;
		}
		return unwrapGatewayResult(reply, fallbackMessage);
	}

	async function readProjects(
		organizationId: string,
		signal?: AbortSignal
	): Promise<WireProject[]> {
		try {
			const res = await readJson(
				`${orgBase(organizationId)}/projects?include_archived=true`,
				'Projects could not be loaded.',
				signal
			);
			return Array.isArray(res.projects) ? res.projects.filter(isWireProject) : [];
		} catch (err) {
			if (signal?.aborted) throw err;
			return [];
		}
	}

	async function loadLookup(
		organizationId: string,
		signal?: AbortSignal
	): Promise<{ lookup: OrgLookup; projects: WireProject[] }> {
		const [view, projects] = await Promise.all([
			orgApi.view(organizationId, signal),
			readProjects(organizationId, signal)
		]);
		return { lookup: buildOrgLookup(view.snapshot, projects), projects };
	}

	async function readTasks(
		organizationId: string,
		params?: URLSearchParams,
		signal?: AbortSignal
	): Promise<WireTaskView[]> {
		const qs = params?.toString();
		const res = await readJson(
			`${orgBase(organizationId)}/tasks${qs ? `?${qs}` : ''}`,
			'Work items could not be loaded.',
			signal
		);
		if (!Array.isArray(res.tasks)) {
			throw {
				source: 'api',
				code: 'unavailable',
				message: 'The tasks response could not be read.'
			} satisfies AppError;
		}
		return res.tasks.filter(isWireTaskView);
	}

	async function inspectRaw(
		organizationId: string,
		refOrId: string,
		signal?: AbortSignal
	): Promise<WireTaskInspect> {
		const res = await readJson(
			`${orgBase(organizationId)}/tasks/${encodeURIComponent(refOrId)}`,
			'The work item could not be loaded.',
			signal
		);
		if (!isWireTaskView(res.task)) {
			throw {
				source: 'api',
				code: 'unavailable',
				message: 'The work item could not be read.'
			} satisfies AppError;
		}
		return res as unknown as WireTaskInspect;
	}

	return { readJson, postJson, readProjects, loadLookup, readTasks, inspectRaw };
}
