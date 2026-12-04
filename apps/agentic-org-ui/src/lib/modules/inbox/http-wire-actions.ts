import { asRec, asStr, type Rec } from '$lib/platform/http/decode';
import type { ToolApproval } from './http-actions';
import type { InboxAction, InboxKind } from './types';

// Decodes an Inbox item's untrusted wire `actions[]` into the actions this client can carry out.
const ACTIONS: ReadonlySet<string> = new Set(['approve', 'deny', 'reply', 'choose', 'dismiss']);

const APPROVAL_DECISIONS: ReadonlyMap<string, InboxAction> = new Map([
	['allow_once', 'approve'],
	['deny', 'deny']
]);

/** Decodes `member.session_approval` Call actions; malformed entries are dropped. `allow_always` is not offered yet. */
export function decodeToolApproval(raw: unknown): ToolApproval | undefined {
	if (!Array.isArray(raw)) return undefined;
	let found: ToolApproval | undefined;
	for (const entry of raw) {
		const r = asRec(entry);
		if (asStr(r?.type) !== 'call' || asStr(r?.op) !== 'member.session_approval') continue;
		const params = asRec(r?.params);
		const employeeId = asStr(params?.employee_id);
		const approvalId = asStr(params?.approval_id);
		const action = APPROVAL_DECISIONS.get(asStr(params?.decision) ?? '');
		const fresh = Array.isArray(r?.fresh) && r.fresh.includes('command_id');
		if (!employeeId || !approvalId || !action || !fresh) continue;
		if (found && (found.employeeId !== employeeId || found.approvalId !== approvalId))
			return undefined;
		found ??= { employeeId, approvalId, actions: [] };
		if (!found.actions.includes(action)) found.actions.push(action);
	}
	return found;
}

function deriveCallAction(
	action: Rec,
	source: string | undefined,
	kind: InboxKind,
	hasChoiceIds: boolean,
	hasBareOptions: boolean
): InboxAction | undefined {
	const op = asStr(action.op);
	const params = asRec(action.params);
	if (op === 'msg.done' || op === 'chat.done') return 'dismiss';
	if (op === 'msg.reply' || op === 'chat.reply') return 'reply';
	if (op === 'msg.answer' || op === 'chat.answer') {
		const optId = asStr(params?.option_id);
		if (optId === 'approve') return 'approve';
		if (optId === 'reject' || optId === 'deny') return 'deny';
		if (optId) return 'choose';
		if (hasChoiceIds) return 'choose';
		if (kind === 'approval' || source === 'approval') return hasBareOptions ? undefined : 'approve';
		return hasBareOptions ? undefined : 'reply';
	}
	return undefined;
}

function deriveFallbackActions(
	source: string | undefined,
	kind: InboxKind,
	hasChoiceIds: boolean,
	hasBareOptions: boolean
): InboxAction[] {
	if (source === 'approval' || kind === 'approval') {
		if (hasChoiceIds) return ['choose'];
		return hasBareOptions ? [] : ['approve', 'deny'];
	}
	if (source === 'mailbox') return ['reply'];
	if (source === 'ask' || kind === 'question' || kind === 'decision') {
		if (hasChoiceIds) return ['choose'];
		return hasBareOptions ? [] : ['reply'];
	}
	return [];
}

function addUnique(list: InboxAction[], action: InboxAction | undefined) {
	if (action && !list.includes(action)) list.push(action);
}

export function callOptionIds(raw: unknown): Partial<Record<'approve' | 'deny', string>> {
	const result: Partial<Record<'approve' | 'deny', string>> = {};
	if (!Array.isArray(raw)) return result;
	for (const entry of raw) {
		const r = asRec(entry);
		if (r?.type !== 'call' || (r.op !== 'chat.answer' && r.op !== 'msg.answer')) continue;
		const id = asStr(asRec(r.params)?.option_id);
		if (id === 'approve') result.approve = id;
		if (id === 'reject' || id === 'deny') result.deny = id;
	}
	return result;
}

/** Other answer Calls become choices using their exact wire option IDs. */
export function callChoices(raw: unknown): { id: string; label: string }[] {
	if (!Array.isArray(raw)) return [];
	return raw.flatMap((entry) => {
		const action = asRec(entry);
		if (action?.type !== 'call' || (action.op !== 'chat.answer' && action.op !== 'msg.answer'))
			return [];
		const id = asStr(asRec(action.params)?.option_id);
		const label = asStr(action.label);
		return id && label && !['approve', 'reject', 'deny'].includes(id) ? [{ id, label }] : [];
	});
}

export function mapActions(params: {
	raw: unknown;
	source: string | undefined;
	kind: InboxKind;
	hasChoiceIds: boolean;
	hasBareOptions: boolean;
	structured?: boolean;
	dismissable: boolean;
	state: 'open' | 'snoozed' | 'handled';
}): InboxAction[] {
	const { raw, source, kind, hasChoiceIds, hasBareOptions, structured, dismissable, state } =
		params;
	if (state === 'handled') return [];
	const out: InboxAction[] = [];
	const entries = Array.isArray(raw) ? raw : [];
	for (const item of entries) {
		if (typeof item === 'string') {
			const word = item === 'reject' ? 'deny' : item;
			if (ACTIONS.has(word)) addUnique(out, word as InboxAction);
			continue;
		}
		const rec = asRec(item);
		if (asStr(rec?.type) === 'call') {
			addUnique(out, deriveCallAction(rec!, source, kind, hasChoiceIds, hasBareOptions));
		}
	}
	if (out.length === 0) {
		for (const action of deriveFallbackActions(source, kind, hasChoiceIds, hasBareOptions)) {
			addUnique(out, action);
		}
	}
	if (dismissable) addUnique(out, 'dismiss');
	if (structured !== undefined) {
		const actions: InboxAction[] = [];
		if (structured && out.some((a) => a !== 'dismiss')) actions.push('answer');
		if (out.includes('dismiss')) actions.push('dismiss');
		return actions;
	}
	return out;
}
