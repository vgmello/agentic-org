import { asRec, asStr, type Rec } from '$lib/platform/http/decode';
import type { ToolApproval } from './http-actions';
import type { InboxAction, InboxKind } from './types';
import { normalizeOptions, normalizeQuestions, optionsOf } from '$lib/platform/http/ask-questions';

// Decodes an Inbox item's untrusted wire `actions[]` into the actions this client can carry out.
const ACTIONS: ReadonlySet<string> = new Set(['reply', 'choose', 'dismiss']);

const APPROVAL_DECISIONS: ReadonlyMap<string, InboxAction> = new Map([
	['allow_once', 'approve'],
	['deny', 'deny']
]);
const APPROVE_IDS = new Set(['approve', 'approved', 'accept', 'yes']);
const DENY_IDS = new Set(['deny', 'denied', 'reject', 'rejected', 'decline', 'no']);

function approvalOption(id: string, isApproval: boolean): 'approve' | 'deny' | undefined {
	if (!isApproval) return undefined;
	if (APPROVE_IDS.has(id)) return 'approve';
	if (DENY_IDS.has(id)) return 'deny';
	return undefined;
}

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
	hasBareOptions: boolean,
	inlineReply: boolean
): InboxAction | undefined {
	const op = asStr(action.op);
	const params = asRec(action.params);
	if (op === 'msg.done' || op === 'chat.done') return 'dismiss';
	if (op === 'msg.reply' || op === 'chat.reply') return 'reply';
	if (op === 'msg.answer' || op === 'chat.answer') {
		const optId = asStr(params?.option_id);
		if (optId)
			return approvalOption(optId, kind === 'approval' || source === 'approval') ?? 'choose';
		if (hasChoiceIds) return 'choose';
		if (inlineReply) return 'reply';
		if ((kind === 'approval' || source === 'approval') && !inlineReply) return undefined;
		return hasBareOptions ? undefined : 'reply';
	}
	return undefined;
}

function deriveFallbackActions(
	source: string | undefined,
	kind: InboxKind,
	hasChoiceIds: boolean,
	hasBareOptions: boolean,
	inlineReply: boolean
): InboxAction[] {
	if (source === 'approval' || kind === 'approval') {
		if (hasChoiceIds) return ['choose'];
		return inlineReply ? ['reply'] : [];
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

function callOptionIds(
	raw: unknown,
	isApproval: boolean
): Partial<Record<'approve' | 'deny', string>> {
	const result: Partial<Record<'approve' | 'deny', string>> = {};
	if (!Array.isArray(raw)) return result;
	for (const entry of raw) {
		const r = asRec(entry);
		if (r?.type !== 'call' || (r.op !== 'chat.answer' && r.op !== 'msg.answer')) continue;
		const id = asStr(asRec(r.params)?.option_id);
		if (!id) continue;
		const action = approvalOption(id, isApproval);
		if (action) result[action] = id;
	}
	return result;
}

/** Other answer Calls become choices using their exact wire option IDs. */
function callChoices(raw: unknown, isApproval: boolean): { id: string; label: string }[] {
	if (!Array.isArray(raw)) return [];
	return raw.flatMap((entry) => {
		const action = asRec(entry);
		if (action?.type !== 'call' || (action.op !== 'chat.answer' && action.op !== 'msg.answer'))
			return [];
		const id = asStr(asRec(action.params)?.option_id);
		const label = asStr(action.label);
		return id && label && !approvalOption(id, isApproval) ? [{ id, label }] : [];
	});
}

/** Keep single questions inline; only multi-question or multi-select cards need answers[]. */
export function decodeAskOptions(raw: Rec, kind: InboxKind, source: string | undefined) {
	const isApproval = kind === 'approval' || source === 'approval';
	const optionIds = callOptionIds(raw.actions, isApproval);
	const questions = normalizeQuestions(raw.questions);
	const single = questions?.length === 1 ? questions[0] : undefined;
	let structured: boolean | undefined;
	if (raw.questions !== undefined && (!Array.isArray(raw.questions) || raw.questions.length)) {
		if (!questions) structured = false;
		else if (questions.length > 1 || (single?.question_type === 'choice' && single.allow_multiple))
			structured = true;
	}
	const inlineReply = single?.question_type === 'free_text';
	const typedOptions = normalizeOptions(raw.options);
	const questionOptions = single && optionsOf(single);
	const choices = inlineReply
		? undefined
		: (
				typedOptions ??
				(questionOptions?.length ? questionOptions : undefined) ??
				normalizeOptions(callChoices(raw.actions, isApproval))
			)?.map((option) => {
				const merged = {
					...questionOptions?.find((candidate) => candidate.id === option.id),
					...option
				};
				return merged.is_default === undefined && merged.id === single?.default_option
					? { ...merged, is_default: true }
					: merged;
			});
	return { optionIds, questions, choices, structured, inlineReply };
}

export function mapActions(params: {
	raw: unknown;
	source: string | undefined;
	kind: InboxKind;
	hasChoiceIds: boolean;
	hasBareOptions: boolean;
	structured?: boolean;
	inlineReply?: boolean;
	dismissable: boolean;
	state: 'open' | 'snoozed' | 'handled';
}): InboxAction[] {
	const {
		raw,
		source,
		kind,
		hasChoiceIds,
		hasBareOptions,
		structured,
		inlineReply = false,
		dismissable,
		state
	} = params;
	if (state === 'handled') return [];
	const out: InboxAction[] = [];
	const entries = Array.isArray(raw) ? raw : [];
	for (const item of entries) {
		if (typeof item === 'string') {
			if (ACTIONS.has(item)) addUnique(out, item as InboxAction);
			continue;
		}
		const rec = asRec(item);
		if (asStr(rec?.type) === 'call') {
			addUnique(
				out,
				deriveCallAction(rec!, source, kind, hasChoiceIds, hasBareOptions, inlineReply)
			);
		}
	}
	if (out.length === 0) {
		for (const action of deriveFallbackActions(
			source,
			kind,
			hasChoiceIds,
			hasBareOptions,
			inlineReply
		)) {
			addUnique(out, action);
		}
	}
	if (dismissable) addUnique(out, 'dismiss');
	if (structured !== undefined) {
		const actions: InboxAction[] = [];
		if (
			structured &&
			(out.some((a) => a !== 'dismiss') || source === 'approval' || source === 'ask')
		)
			actions.push('answer');
		if (out.includes('dismiss')) actions.push('dismiss');
		return actions;
	}
	return out;
}
