// The Assignee list's presence words come from the office's one presence store, never a guess (TASK-376).
import { memberPresence } from '$lib/platform/auth/presence-api';
import { PRESENCE_WORD } from '$lib/platform/workspace/presence';
import type { Choices } from './types';

/** The choices with each employee's presence word, where the office reports one. */
export function withPresence<C extends Choices | null | undefined>(
	choices: C,
	organizationId: string
): C {
	if (!choices) return choices;
	const words = memberPresence.words(organizationId);
	const employees = choices.employees.map((e) =>
		words[e.id] ? { ...e, availability: PRESENCE_WORD[words[e.id]] } : e
	);
	return { ...choices, employees };
}
