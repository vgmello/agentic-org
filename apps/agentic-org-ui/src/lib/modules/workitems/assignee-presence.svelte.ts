// The Assignee list's presence words come from the office's one presence store, never a guess (TASK-376).
// The store and its feed load on first use, keeping them out of the work route's first chunk (bundle budget).
import { PRESENCE_WORD } from '$lib/platform/workspace/presence';
import type { Choices } from './types';

let store = $state.raw<typeof import('$lib/platform/auth/presence-api').memberPresence>();
let loading = false;

/** The choices with each employee's presence word, where the office reports one. */
export function withAssigneePresence<C extends Choices | null | undefined>(
	choices: C,
	organizationId: string
): C {
	if (!choices) return choices;
	if (!store) {
		if (!loading) {
			loading = true;
			import('$lib/platform/auth/presence-api').then(
				(m) => (store = m.memberPresence),
				() => (loading = false)
			);
		}
		return choices;
	}
	const words = store.words(organizationId);
	const employees = choices.employees.map((e) =>
		words[e.id] ? { ...e, availability: PRESENCE_WORD[words[e.id]] } : e
	);
	return { ...choices, employees };
}
