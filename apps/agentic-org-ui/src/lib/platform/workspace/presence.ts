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

/** Live facts by member id: the presence word, and the key of the task the agent's live turn serves. */
export interface PresenceCards {
	words: Record<string, PresenceId>;
	tasks: Record<string, string>;
}

/** The presence route's directory cards; an unknown word or an absent/empty `current_task_id` is left out. */
export function decodePresenceCards(members: unknown): PresenceCards {
	const cards: PresenceCards = { words: {}, tasks: {} };
	for (const card of asArr(members)) {
		const r = asRec(card);
		const id = asNonEmptyStr(r?.id);
		if (!id) continue;
		const presence = decodePresence(r?.presence);
		const task = asNonEmptyStr(r?.current_task_id);
		if (presence) cards.words[id] = presence;
		if (task) cards.tasks[id] = task;
	}
	return cards;
}
