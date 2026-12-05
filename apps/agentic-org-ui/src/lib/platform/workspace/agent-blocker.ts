// What an agent's session waits on (org-proto `sessions::Blocker`), decoded and worded once for the
// member profile and the task Run line. Names come from a caller lookup; an unresolved one is "someone".
import { asNonEmptyStr, asRec, asStr } from '$lib/platform/http/decode';

export type AgentBlocker =
	| { kind: 'ask'; askId: string; targetMemberId?: string }
	| { kind: 'approval'; approvalId: string; tool: string; inboxRef: string }
	| { kind: 'stall' }
	| { kind: 'recovery_required'; reason: string }
	| { kind: 'wake_refused'; reason: string };

type NameOf = (memberId: string) => string | undefined;

/** Absent, malformed or an unknown kind is ignored, never guessed. */
export function decodeAgentBlocker(value: unknown): AgentBlocker | undefined {
	const r = asRec(value);
	switch (r?.kind) {
		case 'ask': {
			const askId = asNonEmptyStr(r.ask_id);
			const target = asNonEmptyStr(r.target_member_id);
			if (!askId) return undefined;
			return { kind: 'ask', askId, ...(target ? { targetMemberId: target } : {}) };
		}
		case 'approval': {
			const approvalId = asNonEmptyStr(r.approval_id);
			const tool = asNonEmptyStr(r.tool);
			const inboxRef = asNonEmptyStr(r.inbox_ref);
			if (!approvalId || !tool || !inboxRef) return undefined;
			return { kind: 'approval', approvalId, tool, inboxRef };
		}
		case 'stall':
			return { kind: 'stall' };
		case 'recovery_required': {
			const reason = asStr(r.reason);
			return reason === undefined ? undefined : { kind: 'recovery_required', reason };
		}
		case 'wake_refused': {
			const reason = asStr(r.reason);
			return reason === undefined ? undefined : { kind: 'wake_refused', reason };
		}
		default:
			return undefined;
	}
}

const nameOrSomeone = (id: string | undefined, nameOf: NameOf) => (id && nameOf(id)) || 'someone';

export const queuedText = (agentId: string, nameOf: NameOf) =>
	`Queued for ${nameOrSomeone(agentId, nameOf)}`;

/** The blocker in words, and for an approval the Inbox item that clears it. */
export function agentBlockerCopy(
	b: AgentBlocker,
	nameOf: NameOf
): { text: string; inboxRef?: string } {
	switch (b.kind) {
		case 'approval':
			return { text: `Waiting on approval for ${b.tool}`, inboxRef: b.inboxRef };
		case 'ask':
			return { text: `Waiting for an answer from ${nameOrSomeone(b.targetMemberId, nameOf)}` };
		case 'stall':
			return { text: 'Stalled' };
		case 'recovery_required':
			return { text: `Needs recovery: ${b.reason}` };
		case 'wake_refused':
			return { text: b.reason ? `Unable to run: ${b.reason}` : 'Unable to run' };
	}
}
