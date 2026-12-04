import { appSession } from '$lib/platform/auth/app-session.svelte';
import { toAppError, type ApiErrorCode } from '$lib/proto';
import {
	isRef,
	normalizeRef,
	workItemsApi,
	type TaskDetail,
	type WorkItemsApi
} from '$lib/modules/workitems';

export type ItemPanelState =
	| { phase: 'idle' }
	| { phase: 'loading'; key: string }
	| { phase: 'ready'; key: string; task: TaskDetail }
	| { phase: 'not_found'; key: string }
	| { phase: 'error'; key: string; code: ApiErrorCode | string; message: string };

/**
 * The Activity item panel's load: `?item=<task key>` opens one task beside the stream.
 *
 * The task is read through `workItemsApi.task`, the read the work detail page uses. One
 * `AbortController` serves each load; it is aborted by a new key, `dispose()` and the end of the
 * session, and a result that arrives after that is dropped.
 *
 * A task the caller may not read is shown as `not_found`, so the panel never says it exists. The
 * office's `tasks.inspect` (`dispatch_inspect`, crates/org-office-server/src/task_calls.rs) takes no
 * per-task read check and allows any active member to read (`requires_owner`,
 * crates/org-office-server/src/serve/host/authority.rs), so `not_authorized` is not expected today;
 * mapping it here keeps the panel from leaking existence if that rule tightens.
 */
export class ItemPanelController {
	#state = $state.raw<ItemPanelState>({ phase: 'idle' });
	#request: AbortController | undefined;
	#key: string | null = null;
	#org: string | null = null;
	#disposed = false;
	readonly #stopSessionWatch: () => void;

	constructor(
		private readonly opts: {
			organizationId: () => string;
			api?: Pick<WorkItemsApi, 'task'>;
		}
	) {
		this.#stopSessionWatch = appSession.onSessionEnded(() => this.#reset());
	}

	get state(): ItemPanelState {
		return this.#state;
	}

	/**
	 * Follows `?item=`: a task key, or null when the panel is closed. The load is keyed by
	 * (organization, key), so the same key in another organization reloads.
	 */
	open(raw: string | null) {
		if (this.#disposed) return;
		const org = this.opts.organizationId();
		if (raw === this.#key && org === this.#org) return;
		this.#abort();
		this.#key = raw;
		this.#org = org;
		if (raw === null) {
			this.#state = { phase: 'idle' };
			return;
		}
		if (!isRef(raw)) {
			this.#state = { phase: 'not_found', key: raw };
			return;
		}
		const key = normalizeRef(raw);
		const request = new AbortController();
		this.#request = request;
		this.#state = { phase: 'loading', key };
		void this.#load(org, key, request);
	}

	dispose() {
		this.#disposed = true;
		this.#stopSessionWatch();
		this.#reset();
	}

	async #load(org: string, key: string, request: AbortController) {
		const api = this.opts.api ?? workItemsApi;
		let next: ItemPanelState;
		try {
			const task = await api.task(org, key, request.signal);
			next = { phase: 'ready', key, task };
		} catch (e) {
			const err = toAppError(e);
			next =
				err.source === 'api' && (err.code === 'not_found' || err.code === 'not_authorized')
					? { phase: 'not_found', key }
					: { phase: 'error', key, code: err.code, message: err.message };
		}
		if (this.#request !== request || request.signal.aborted) return;
		this.#request = undefined;
		this.#state = next;
	}

	#abort() {
		this.#request?.abort();
		this.#request = undefined;
	}

	#reset() {
		this.#abort();
		this.#key = null;
		this.#org = null;
		this.#state = { phase: 'idle' };
	}
}
