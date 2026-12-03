// The one presence vocabulary and its words (our-org-in-the-app §5): Chat, the task Assignee list and Members say
// the same thing. Wire words are org-proto `MemberPresence`; an unknown word claims nothing, never "available".
import { asArr, asNonEmptyStr, asRec } from '$lib/platform/http/decode';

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

/** The presence route's directory cards as words by member id; a card without a known word is left out. */
export function decodePresenceCards(members: unknown): Record<string, PresenceId> {
	const words: Record<string, PresenceId> = {};
	for (const card of asArr(members)) {
		const r = asRec(card);
		const id = asNonEmptyStr(r?.id);
		const presence = decodePresence(r?.presence);
		if (id && presence) words[id] = presence;
	}
	return words;
}
