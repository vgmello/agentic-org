import { appSession } from '$lib/platform/auth/app-session.svelte';
import { toAppError, type ApiErrorCode } from '$lib/proto';
import { presentConnection, type ConnectionDisplay } from './connections-present';
import type { WireConnection, WireProfile } from './http-wire';
import { presentProfiles, type ProfileDisplay } from './profiles-present';
import { createSetupReaders, type SetupReaders, type WireBinding } from './setup-readers';

export type AgentSetupState =
	| { phase: 'loading'; failure?: { code: ApiErrorCode | string; message: string } }
	| { phase: 'ready' }
	| { phase: 'error'; code: ApiErrorCode | string; message: string };

interface SetupData {
	connections: WireConnection[];
	profiles: WireProfile[];
	bindings: WireBinding[];
}

const EMPTY: SetupData = { connections: [], profiles: [], bindings: [] };

/**
 * What Settings › Agent setup's connection and runtimes pages show: provider connections, model profiles and
 * office bindings, read through the P1 `SetupReaders` (no new routes).
 *
 * One `AbortController` serves each load; it is aborted by a reload, `dispose()` and the end of the session, and
 * a result that arrives after that is dropped. `connections` and `profiles` are `$derived` from the loaded data.
 * The load is keyed by organization: the page calls `sync()` when the organization may have changed.
 *
 * After the provider wizard creates a connection (`wizard.status === 'created'`) the page calls `reload()`; the
 * controllers stay uncoupled.
 *
 * A reader that rejects (the readers throw the structured API error) gives the `error` state with its code.
 */
export class AgentSetupController {
	#state = $state.raw<AgentSetupState>({ phase: 'loading' });
	#data = $state.raw<SetupData>(EMPTY);
	#request: AbortController | undefined;
	#org: string | null = null;
	#disposed = false;
	readonly #stopSessionWatch: () => void;

	readonly connections: ConnectionDisplay[] = $derived(
		this.#data.connections.map((c) => presentConnection(c, this.#data.bindings))
	);
	readonly profiles: ProfileDisplay[] = $derived(
		presentProfiles(this.#data.profiles, this.#data.connections, this.#data.bindings)
	);

	constructor(private readonly opts: { organizationId: () => string; readers?: SetupReaders }) {
		this.#stopSessionWatch = appSession.onSessionEnded(() => this.#reset());
	}

	get state(): AgentSetupState {
		return this.#state;
	}

	/** Loads on first call and again when the organization changed since the last load. */
	sync(): void {
		if (this.#disposed) return;
		if (this.opts.organizationId() !== this.#org) this.reload();
	}

	reload(): void {
		if (this.#disposed) return;
		const org = this.opts.organizationId();
		this.#abort();
		if (org !== this.#org) this.#data = EMPTY;
		this.#org = org;
		const request = new AbortController();
		this.#request = request;
		// A reload that follows a failure keeps it, so the page can leave its error (and Retry) mounted.
		const prev = this.#state;
		const failure =
			prev.phase === 'error'
				? { code: prev.code, message: prev.message }
				: prev.phase === 'loading'
					? prev.failure
					: undefined;
		this.#state = failure ? { phase: 'loading', failure } : { phase: 'loading' };
		void this.#load(org, request);
	}

	dispose(): void {
		this.#disposed = true;
		this.#stopSessionWatch();
		this.#abort();
	}

	async #load(org: string, request: AbortController): Promise<void> {
		const readers = this.opts.readers ?? defaultReaders();
		const { signal } = request;
		let data: SetupData | undefined;
		let failure: AgentSetupState | undefined;
		try {
			const [connections, profiles, bindings] = await Promise.all([
				readers.readConnections(org, signal),
				readers.readProfiles(org, signal),
				readers.readBindings(org, signal)
			]);
			data = { connections, profiles, bindings };
		} catch (e) {
			const err = toAppError(e);
			failure = { phase: 'error', code: err.code, message: err.message };
		}
		if (this.#request !== request || signal.aborted) return;
		this.#request = undefined;
		if (data) this.#data = data;
		this.#state = failure ?? { phase: 'ready' };
	}

	/** The session ended: drop the old account's data so the next `sync()` loads again. */
	#reset(): void {
		this.#abort();
		this.#org = null;
		this.#data = EMPTY;
		this.#state = { phase: 'loading' };
	}

	#abort(): void {
		this.#request?.abort();
		this.#request = undefined;
	}
}

let readers: SetupReaders | undefined;
function defaultReaders(): SetupReaders {
	readers ??= createSetupReaders({
		read: (path, signal) => appSession.controller().read(path, signal)
	});
	return readers;
}
