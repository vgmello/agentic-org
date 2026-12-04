import type { InboxAction, InboxRequest } from './types';

export function requestAction(params: {
	base: string;
	msgId: string;
	request: InboxRequest;
	rawSource?: string;
	choices?: { id: string; label: string }[];
	optionIds?: Partial<Record<'approve' | 'deny', string>>;
	newId: () => string;
}): { path: string; body: unknown; outcome: string } | undefined {
	const { base, msgId, request, rawSource, choices, optionIds, newId } = params;
	switch (request.type) {
		case 'answer':
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, answers: request.answers },
				outcome: 'Answered'
			};
		case 'approve':
			if (!optionIds?.approve) return undefined;
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, option_id: optionIds.approve },
				outcome: 'Approved'
			};
		case 'deny':
			if (!optionIds?.deny) return undefined;
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, option_id: optionIds.deny, text: request.reason },
				outcome: `Denied: ${request.reason}`
			};
		case 'choose': {
			const label = choices?.find((c) => c.id === request.choice)?.label ?? request.choice;
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, option_id: request.choice },
				outcome: `Decided: ${label}`
			};
		}
		case 'reply':
			if (rawSource === 'mailbox') {
				return {
					path: `${base}/chat/reply`,
					body: { id: newId(), to_id: msgId, body: request.text },
					outcome: 'Replied'
				};
			}
			return {
				path: `${base}/chat/answer`,
				body: { ask_id: msgId, text: request.text },
				outcome: 'Answered'
			};
		case 'dismiss':
			return {
				path: `${base}/chat/done`,
				body: { id: msgId },
				outcome: 'Dismissed'
			};
	}
}

/** A pending tool approval decoded from the item's `member.session_approval` Call actions. */
export interface ToolApproval {
	employeeId: string;
	approvalId: string;
	actions: InboxAction[];
}

/** Maps Approve/Deny to the agent session approval route; other requests are unsupported here. */
export function approvalAction(params: {
	base: string;
	approval: ToolApproval;
	request: InboxRequest;
	commandId: string;
}): { path: string; body: unknown; outcome: string } | undefined {
	const { base, approval, request, commandId } = params;
	if (!approval.actions.includes(request.type)) return undefined;
	const path = `${base}/agents/${encodeURIComponent(approval.employeeId)}/approvals`;
	const body = { command_id: commandId, approval_id: approval.approvalId };
	if (request.type === 'approve') {
		return { path, body: { ...body, decision: 'allow_once' }, outcome: 'Approved' };
	}
	if (request.type !== 'deny') return undefined;
	// The office marks the deny reason optional (`ActionInput.required: false`).
	const reason = request.reason.trim();
	return reason
		? { path, body: { ...body, decision: 'deny', reason }, outcome: `Denied: ${reason}` }
		: { path, body: { ...body, decision: 'deny' }, outcome: 'Denied' };
}
