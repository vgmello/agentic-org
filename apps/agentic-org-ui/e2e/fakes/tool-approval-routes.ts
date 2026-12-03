// Playwright fake of the unified Inbox read with pending tool approvals and of
// `POST /api/v1/organizations/{org}/agents/{employee_id}/approvals`. The body is refused like the
// server's `deny_unknown_fields` `ApprovalBody`; answered approvals leave the next Inbox read.
import type { Page } from '@playwright/test';

export interface ToolApprovalFake {
	employeeId: string;
	approvalId: string;
	tool: string;
}

export const UNKNOWN_TEAM_ID = '01a23558-7c62-70db-af16-ac0b0d274fe3';
const APPROVAL_FIELDS = new Set(['command_id', 'approval_id', 'decision', 'reason']);
const DECISIONS = new Set(['allow_once', 'allow_always', 'deny']);
const json = (status: number, body: unknown) => ({
	status,
	contentType: 'application/json',
	body: JSON.stringify(body)
});

function wireItem({ employeeId, approvalId, tool }: ToolApprovalFake) {
	const call = (label: string, decision: string, input?: unknown) => ({
		type: 'call',
		label,
		op: 'member.session_approval',
		params: { employee_id: employeeId, approval_id: approvalId, decision },
		fresh: ['command_id'],
		...(input ? { input } : {})
	});
	return {
		ref: `office-hq:tool_approval:${employeeId}:${approvalId}`,
		source: 'tool_approval',
		kind: 'approval',
		member: employeeId,
		// A team id the organization snapshot does not know: the card must not print it.
		team: UNKNOWN_TEAM_ID,
		summary: `Kai requests approval to use ${tool}`,
		context: `Run ${tool} to finish the release check.`,
		created_at_ms: Date.now() - 60_000,
		state: 'open',
		clears: 'answered',
		dismissable: false,
		actions: [
			call('Allow once', 'allow_once'),
			call('Allow always', 'allow_always'),
			call('Deny', 'deny', { field: 'reason', required: false, max_chars: 500 }),
			{ type: 'open', label: 'Open agent', open: { target: 'member', id: employeeId } }
		]
	};
}

/** Serves `pending` through the Inbox and records every accepted approval body. */
export async function fakeToolApprovalRoutes(page: Page, pending: ToolApprovalFake[]) {
	const answered: Record<string, unknown>[] = [];
	await page.route('**/api/v1/organizations/*/inbox', (route) =>
		route.fulfill(json(200, { result: { items: pending.map(wireItem), degraded: [] } }))
	);
	await page.route('**/api/v1/organizations/*/external-auth/pending', (route) =>
		route.fulfill(json(200, { result: { pending: [] } }))
	);
	await page.route('**/api/v1/organizations/*/chat/inbox', (route) =>
		route.fulfill(json(200, { result: { items: [] } }))
	);
	await page.route('**/api/v1/organizations/*/agents/*/approvals', async (route) => {
		const employeeId = decodeURIComponent(new URL(route.request().url()).pathname.split('/')[6]);
		const body = JSON.parse(route.request().postData() ?? 'null') as Record<string, unknown>;
		const index = pending.findIndex(
			(p) => p.employeeId === employeeId && p.approvalId === body?.approval_id
		);
		const valid =
			route.request().method() === 'POST' &&
			body !== null &&
			typeof body === 'object' &&
			Object.keys(body).every((key) => APPROVAL_FIELDS.has(key)) &&
			typeof body.command_id === 'string' &&
			DECISIONS.has(body.decision as string);
		if (!valid) {
			return route.fulfill(
				json(400, { error: { code: 'invalid', message: 'Bad approval body.' } })
			);
		}
		if (index < 0) {
			return route.fulfill(
				json(404, { error: { code: 'not_found', message: 'No such approval.' } })
			);
		}
		pending.splice(index, 1);
		answered.push(body);
		await route.fulfill(json(200, { result: { approval_id: body.approval_id } }));
	});
	return answered;
}
