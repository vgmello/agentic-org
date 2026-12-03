import type { Component, ComponentProps } from 'svelte';
import type RequestActionDialog from './RequestActionDialog.svelte';

type Dialog = Component<ComponentProps<typeof RequestActionDialog>>;
export type RequestAction = 'changes' | 'merge';

/**
 * Which request action dialog is open, loading it on first use so production (whose API offers neither action)
 * never fetches it. A failed load clears the action and reports it; opening again retries.
 */
export class RequestActionState {
	action = $state<RequestAction>();
	dialog = $state<Dialog>();
	loadError = $state<string>();
	#load: () => Promise<{ default: Dialog }>;

	constructor(
		load: () => Promise<{ default: Dialog }> = () => import('./RequestActionDialog.svelte')
	) {
		this.#load = load;
	}

	open(kind: RequestAction): Promise<void> {
		this.action = kind;
		this.loadError = undefined;
		if (this.dialog) return Promise.resolve();
		return this.#load().then(
			(m) => {
				this.dialog = m.default;
			},
			() => {
				this.action = undefined;
				this.loadError = 'Could not load that action. Try again.';
			}
		);
	}

	close = () => {
		this.action = undefined;
	};
}
