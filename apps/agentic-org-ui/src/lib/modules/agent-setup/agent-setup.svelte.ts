import { appSession } from '$lib/platform/auth/app-session.svelte';
import { toAppError, type ApiErrorCode } from '$lib/proto';
import { presentConnection, type ConnectionDisplay } from './connections-present';
import type { WireConnection, WireProfile } from './http-wire';
import { presentProfiles, type ProfileDisplay } from './profiles-present';
import { createSetupReaders, type SetupReaders, type WireBinding } from './setup-readers';
import type { CliRuntimesResult } from './types';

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
const EMPTY_CLI_RUNTIMES: CliRuntimesResult = { officeId: '', runtimes: [] };

function carryFailure(
	prev: AgentSetupState
): { code: ApiErrorCode | string; message: string } | undefined {
	return prev.phase === 'error'
		? { code: prev.code, message: prev.message }
		: prev.phase === 'loading'
			? prev.failure
			: undefined;
}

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
	#includeArchived = $state(false);
	#request: AbortController | undefined;
	#epoch = 0;
	#org: string | null = null;
	#cliState = $state.raw<AgentSetupState>({ phase: 'loading' });
	#cliData = $state.raw<CliRuntimesResult>(EMPTY_CLI_RUNTIMES);
	#cliRequest: AbortController | undefined;
	#cliEpoch = 0;
	#cliOrg: string | null = null;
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

	get includeArchived(): boolean {
		return this.#includeArchived;
	}

	setIncludeArchived(next: boolean): void {
		if (this.#disposed || this.#includeArchived === next) return;
		this.#includeArchived = next;
		void this.reload();
	}

	get cliRuntimesState(): AgentSetupState {
		return this.#cliState;
	}

	get cliRuntimes(): CliRuntimesResult {
		return this.#cliData;
	}

	/** Loads on first call and again when the organization changed since the last load. */
	sync(): void {
		if (this.#disposed) return;
		if (this.opts.organizationId() !== this.#org) void this.reload();
	}

	/** Loads detected CLI runtimes on first call and again when the organization changed. */
	syncCliRuntimes(): void {
		if (this.#disposed) return;
		if (this.opts.organizationId() !== this.#cliOrg) this.reloadCliRuntimes();
	}

	reload(): Promise<void> {
		if (this.#disposed) return Promise.resolve();
		const org = this.opts.organizationId();
		this.#abort();
		if (org !== this.#org) {
			this.#data = EMPTY;
			if (this.#cliOrg !== null && org !== this.#cliOrg) {
				this.#abortCli();
				this.#cliOrg = null;
				this.#cliData = EMPTY_CLI_RUNTIMES;
				this.#cliState = { phase: 'loading' };
			}
		}
		this.#org = org;
		const epoch = ++this.#epoch;
		const request = new AbortController();
		this.#request = request;
		// A reload that follows a failure keeps it, so the page can leave its error (and Retry) mounted.
		const failure = carryFailure(this.#state);
		this.#state = failure ? { phase: 'loading', failure } : { phase: 'loading' };
		return this.#load(org, epoch, request);
	}

	reloadCliRuntimes(): void {
		if (this.#disposed) return;
		const org = this.opts.organizationId();
		this.#abortCli();
		if (org !== this.#cliOrg) this.#cliData = EMPTY_CLI_RUNTIMES;
		this.#cliOrg = org;
		const epoch = ++this.#cliEpoch;
		const request = new AbortController();
		this.#cliRequest = request;
		const failure = carryFailure(this.#cliState);
		this.#cliState = failure ? { phase: 'loading', failure } : { phase: 'loading' };
		void this.#loadCliRuntimes(org, epoch, request);
	}

	dispose(): void {
		this.#disposed = true;
		this.#stopSessionWatch();
		this.#abort();
		this.#abortCli();
	}

	async #load(org: string, epoch: number, request: AbortController): Promise<void> {
		const readers = this.opts.readers ?? defaultReaders();
		const { signal } = request;
		let data: SetupData | undefined;
		let failure: AgentSetupState | undefined;
		try {
			const [connections, profiles, bindings] = await Promise.all([
				readers.readConnections(org, { includeArchived: this.#includeArchived, signal }),
				readers.readProfiles(org, signal),
				readers.readBindings(org, signal)
			]);
			data = { connections, profiles, bindings };
		} catch (e) {
			const err = toAppError(e);
			failure = { phase: 'error', code: err.code, message: err.message };
		}
		if (this.#disposed || this.#epoch !== epoch || this.#request !== request || signal.aborted) {
			return;
		}
		this.#request = undefined;
		if (data) this.#data = data;
		this.#state = failure ?? { phase: 'ready' };
	}

	async #loadCliRuntimes(org: string, epoch: number, request: AbortController): Promise<void> {
		const readers = this.opts.readers ?? defaultReaders();
		const { signal } = request;
		let result: CliRuntimesResult | undefined;
		let failure: AgentSetupState | undefined;
		try {
			result = await readers.readCliRuntimes(org, { signal });
		} catch (e) {
			const err = toAppError(e);
			failure = { phase: 'error', code: err.code, message: err.message };
		}
		if (
			this.#disposed ||
			this.#cliEpoch !== epoch ||
			this.#cliRequest !== request ||
			signal.aborted
		) {
			return;
		}
		this.#cliRequest = undefined;
		if (result) this.#cliData = result;
		this.#cliState = failure ?? { phase: 'ready' };
	}

	/** The session ended: drop the old account's data so the next `sync()` loads again. */
	#reset(): void {
		this.#abort();
		this.#abortCli();
		this.#org = null;
		this.#cliOrg = null;
		this.#includeArchived = false;
		this.#data = EMPTY;
		this.#cliData = EMPTY_CLI_RUNTIMES;
		this.#state = { phase: 'loading' };
		this.#cliState = { phase: 'loading' };
	}

	#abort(): void {
		this.#epoch++;
		this.#request?.abort();
		this.#request = undefined;
	}

	#abortCli(): void {
		this.#cliEpoch++;
		this.#cliRequest?.abort();
		this.#cliRequest = undefined;
	}
}

let readers: SetupReaders | undefined;
function defaultReaders(): SetupReaders {
	readers ??= createSetupReaders({
		read: (path, signal) => appSession.controller().read(path, signal)
	});
	return readers;
}
