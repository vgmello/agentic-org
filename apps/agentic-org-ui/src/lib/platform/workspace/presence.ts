// The one presence vocabulary and its words (our-org-in-the-app §5): Chat, the task Assignee list and Members say
// the same thing. Wire words are org-proto `MemberPresence`; an unknown word claims nothing, never "available".
import { asArr, asNonEmptyStr, asRec } from '$lib/platform/http/decode';
import type { ExternalSessionSummary, LeaseState, MemberSessionMode } from '$lib/proto';

export type { ExternalSessionSummary, LeaseState, MemberSessionMode };

export type PresenceId =
	| 'needs_you'
	| 'with_you'
	| 'working'
	| 'waiting_answer'
	| 'paused'
	| 'unable_to_run'
	| 'available'
	| 'offline'
	| 'unknown';

export const PRESENCE_WORD: Record<PresenceId, string> = {
	needs_you: 'Needs you',
	with_you: 'With you',
	working: 'Working',
	waiting_answer: 'Waiting for an answer',
	paused: 'Paused',
	unable_to_run: 'Unable to run',
	available: 'Available',
	offline: 'Offline',
	unknown: 'Status unknown'
};

export type PresenceTone = 'accent' | 'ok' | 'warn' | 'bad' | 'muted';

/** The one colour per presence word. Every surface (badge, avatar dot, orb rail, person panel) reads this. */
export const PRESENCE_TONE: Record<PresenceId, PresenceTone> = {
	needs_you: 'warn',
	with_you: 'accent',
	working: 'accent',
	waiting_answer: 'warn',
	paused: 'muted',
	unable_to_run: 'bad',
	available: 'ok',
	offline: 'muted',
	unknown: 'muted'
};

/** Theme tokens (CSS variables), never raw colours, so every theme carries the map. */
export const PRESENCE_TONE_VAR: Record<PresenceTone, string> = {
	accent: 'var(--tone-accent)',
	ok: 'var(--tone-ok)',
	warn: 'var(--tone-warn)',
	bad: 'var(--tone-bad)',
	muted: 'var(--fg-muted)'
};

/** The dot colour (a CSS `var(...)`) for a presence word. */
export const presenceColor = (id: PresenceId): string => PRESENCE_TONE_VAR[PRESENCE_TONE[id]];

/** The presence word an agent-orb state reads as, so the orb's dot uses the one colour map. */
const ORB_PRESENCE: Record<string, PresenceId> = {
	working: 'working',
	thinking: 'working',
	attention: 'needs_you',
	idle: 'available',
	paused: 'paused',
	offline: 'offline'
};

export const orbPresenceColor = (orbState: string): string =>
	presenceColor(ORB_PRESENCE[orbState] ?? 'unknown');

const WIRE: Record<string, PresenceId> = {
	available: 'available',
	busy: 'working',
	needs_you: 'needs_you',
	waiting_for_answer: 'waiting_answer',
	unable_to_run: 'unable_to_run',
	paused: 'paused',
	with_you: 'with_you',
	offline: 'offline'
};

export const decodePresence = (value: unknown): PresenceId | undefined =>
	typeof value === 'string' && Object.hasOwn(WIRE, value) ? WIRE[value] : undefined;

const SESSION_MODES: Readonly<Record<string, MemberSessionMode>> = {
	external: 'external',
	office_managed: 'office_managed',
	local_human: 'local_human'
};

const LEASE_STATES: Readonly<Record<string, LeaseState>> = {
	active: 'active',
	expiring: 'expiring',
	expired: 'expired'
};

export const decodeSessionMode = (value: unknown): MemberSessionMode | undefined =>
	typeof value === 'string' && Object.hasOwn(SESSION_MODES, value)
		? SESSION_MODES[value]
		: undefined;

export const decodeLeaseState = (value: unknown): LeaseState | undefined =>
	typeof value === 'string' && Object.hasOwn(LEASE_STATES, value) ? LEASE_STATES[value] : undefined;

/** Decodes a public external session summary, discarding unknown/private fields and failing closed on missing required fields. */
export function decodeExternalSession(value: unknown): ExternalSessionSummary | undefined {
	const r = asRec(value);
	if (!r) return undefined;
	const lease_state = decodeLeaseState(r.lease_state);
	const connected_office_id = asNonEmptyStr(r.connected_office_id);
	const connected_office_name = asNonEmptyStr(r.connected_office_name);
	const lease_expires_at = asNonEmptyStr(r.lease_expires_at);
	if (!lease_state || !connected_office_id || !connected_office_name || !lease_expires_at) {
		return undefined;
	}
	const harness = asNonEmptyStr(r.harness);
	return {
		...(harness ? { harness } : {}),
		connected_office_id,
		connected_office_name,
		lease_state,
		lease_expires_at
	};
}

/** Fail-closed external session check: returns summary ONLY when `session_mode === 'external'` and summary decodes cleanly. */
export function decodeExternalMemberSession(
	sessionMode: unknown,
	externalSession: unknown
): ExternalSessionSummary | undefined {
	if (decodeSessionMode(sessionMode) !== 'external') return undefined;
	return decodeExternalSession(externalSession);
}

/**
 * Resolves external sessions for an organization: live presence is authoritative once ready (so revocations
 * clear immediately), falling back to validated snapshot members before the first presence list resolves.
 */
export function resolveExternalSessions(
	live: Readonly<Record<string, ExternalSessionSummary>>,
	ready: boolean,
	snapshotMembers?: readonly {
		id: string;
		session_mode?: unknown;
		external_session?: unknown;
	}[]
): Readonly<Record<string, ExternalSessionSummary>> {
	if (ready || !snapshotMembers?.length) return live;
	let merged: Record<string, ExternalSessionSummary> | undefined;
	for (const m of snapshotMembers) {
		if (Object.hasOwn(live, m.id)) continue;
		const ext = decodeExternalMemberSession(m.session_mode, m.external_session);
		if (!ext) continue;
		merged ??= { ...live };
		merged[m.id] = ext;
	}
	return merged ?? live;
}

/** Live facts by member id: the presence word, active task key, and validated external session summary. */
export interface PresenceCards {
	words: Record<string, PresenceId>;
	tasks: Record<string, string>;
	externalSessions: Record<string, ExternalSessionSummary>;
}

/** The presence route's directory cards; unknown words, absent tasks, and non-external/malformed sessions are left out. */
export function decodePresenceCards(members: unknown): PresenceCards {
	const cards: PresenceCards = { words: {}, tasks: {}, externalSessions: {} };
	for (const card of asArr(members)) {
		const r = asRec(card);
		const id = asNonEmptyStr(r?.id);
		if (!id) continue;
		const presence = decodePresence(r?.presence);
		const task = asNonEmptyStr(r?.current_task_id);
		const external = decodeExternalMemberSession(r?.session_mode, r?.external_session);
		if (presence) cards.words[id] = presence;
		if (task) cards.tasks[id] = task;
		if (external) cards.externalSessions[id] = external;
	}
	return cards;
}
