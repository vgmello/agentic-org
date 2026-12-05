// Reactive Svelte 5 controller for editing, enabling/disabling, archiving, and restoring a single
// provider connection in `Settings -> Agents -> Connections` (`EditConnectionDialog.svelte`).
//
// Idempotency: mints one `command_id` per distinct user action, preserves it across retries after
// unconfirmed outcomes (5xx, 408, 429, network error), and clears it on confirmed success, definite
// 4xx refusal, action change, or session end.
import { newId } from '$lib/modules/organization/commands';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import type { ConnectionDisplay } from './connections-present';
import {
	isValidEndpointUrl,
	isValidLine,
	MAX_CONCURRENT_TURNS,
	MAX_TEXT_CHARS,
	updateProviderConnection,
	type UpdateConnectionDeps,
	type UpdateProviderConnectionParams
} from './connection-update';

export type EditConnectionField = 'name' | 'endpointUrl' | 'maxConcurrentTurns' | 'enabled';
export type EditConnectionStatus = 'editing' | 'submitting' | 'saved';
export type EditConnectionAction = 'save' | 'archive' | 'restore';

const WIRE_FIELDS: Readonly<Record<string, EditConnectionField>> = {
	name: 'name',
	endpoint_url: 'endpointUrl',
	clear_endpoint_url: 'endpointUrl',
	max_concurrent_turns: 'maxConcurrentTurns',
	enabled: 'enabled'
};

const LINE_PROBLEM = `Use a single line of at most ${MAX_TEXT_CHARS} characters.`;
const ENDPOINT_PROBLEM =
	'Use a valid https:// URL or loopback http:// URL without embedded credentials.';

export class ConnectionEditor {
	readonly connection: ConnectionDisplay;
	name = $state('');
	endpointUrl = $state('');
	maxConcurrentTurns = $state('1');
	enabled = $state(true);

	status = $state<EditConnectionStatus>('editing');
	activeAction = $state<EditConnectionAction | undefined>(undefined);
	confirmingArchive = $state(false);
	fieldErrors = $state<Partial<Record<EditConnectionField, string>>>({});
	formError = $state<string | undefined>(undefined);
	conflict = $state(false);

	#organizationId: () => string;
	#deps: Partial<UpdateConnectionDeps>;
	#commandId: string | undefined;
	#commandFingerprint: string | undefined;
	#request: AbortController | undefined;
	#disposed = false;
	readonly #stopSessionEnd: () => void;

	constructor(
		organizationId: () => string,
		connection: ConnectionDisplay,
		deps: Partial<UpdateConnectionDeps> = {}
	) {
		this.#organizationId = organizationId;
		this.connection = connection;
		this.#deps = deps;
		this.name = connection.displayName;
		this.endpointUrl = connection.endpointUrl ?? '';
		this.maxConcurrentTurns = String(connection.maxConcurrentTurns);
		this.enabled = connection.enabled;
		this.#stopSessionEnd = appSession.onSessionEnded(() => this.#onSessionEnded());
	}

	/** The idempotency key of the submit in progress or awaiting retry; none otherwise. */
	get commandId(): string | undefined {
		return this.#commandId;
	}

	get busy(): boolean {
		return this.status === 'submitting';
	}

	get isDirty(): boolean {
		const prevEndpoint = this.connection.endpointUrl ?? '';
		return (
			this.name.trim() !== this.connection.displayName ||
			this.endpointUrl.trim() !== prevEndpoint ||
			this.maxConcurrentTurns.trim() !== String(this.connection.maxConcurrentTurns) ||
			(!this.connection.archived && this.enabled !== this.connection.enabled)
		);
	}

	requestArchive(): void {
		if (this.busy || this.connection.archived) return;
		this.confirmingArchive = true;
		this.formError = undefined;
		this.conflict = false;
	}

	cancelArchive(): void {
		if (this.busy) return;
		this.confirmingArchive = false;
	}

	/** Validates and submits changed connection fields. Returns `true` when saved or no changes needed. */
	async save(): Promise<boolean> {
		if (this.#disposed || this.status === 'saved') return false;
		const errors = this.#validate();
		this.fieldErrors = errors;
		if (Object.keys(errors).length > 0) {
			this.formError = undefined;
			this.conflict = false;
			return false;
		}
		const params = this.#buildSaveParams();
		if (!params) return true;
		return this.#run('save', params);
	}

	/** Archives the connection against its loaded revision. */
	async archive(): Promise<boolean> {
		if (this.#disposed || this.status === 'saved' || this.connection.archived) return false;
		return this.#run('archive', {
			connectionId: this.connection.id,
			expectedVersion: this.connection.revision,
			archived: true
		});
	}

	/** Restores an archived connection against its loaded revision. */
	async restore(): Promise<boolean> {
		if (this.#disposed || this.status === 'saved' || !this.connection.archived) return false;
		return this.#run('restore', {
			connectionId: this.connection.id,
			expectedVersion: this.connection.revision,
			archived: false
		});
	}

	/** Aborts any in-flight update and unsubscribes from session end; call on unmount. */
	dispose(): void {
		this.#disposed = true;
		this.#abort();
		this.#stopSessionEnd();
	}

	#onSessionEnded(): void {
		this.#abort();
		this.#clearCommand();
	}

	#abort(): void {
		const request = this.#request;
		this.#request = undefined;
		request?.abort();
		if (this.status === 'submitting') this.status = 'editing';
		this.activeAction = undefined;
	}

	#clearCommand(): void {
		this.#commandId = undefined;
		this.#commandFingerprint = undefined;
	}

	async #run(
		action: EditConnectionAction,
		params: Omit<UpdateProviderConnectionParams, 'commandId'>
	): Promise<boolean> {
		this.#request?.abort();
		const request = new AbortController();
		this.#request = request;

		const fingerprint = JSON.stringify(params);
		if (this.#commandFingerprint !== fingerprint || !this.#commandId) {
			const mintId = this.#deps.newId ?? newId;
			this.#commandId = mintId();
			this.#commandFingerprint = fingerprint;
		}
		const commandId = this.#commandId;

		this.status = 'submitting';
		this.activeAction = action;
		this.fieldErrors = {};
		this.formError = undefined;
		this.conflict = false;

		const live = () => !this.#disposed && this.#request === request && !request.signal.aborted;
		try {
			const outcome = await updateProviderConnection(
				this.#organizationId(),
				{ ...params, commandId },
				request.signal,
				this.#deps
			);
			if (!live()) return false;
			if (outcome.ok) {
				this.#clearCommand();
				this.status = 'saved';
				this.activeAction = undefined;
				this.confirmingArchive = false;
				return true;
			}
			this.status = 'editing';
			this.activeAction = undefined;
			if (!outcome.definite) {
				// Outcome unconfirmed (5xx, 408, 429): keep the idempotency key for retry.
				this.formError = outcome.message || 'The update may not have been saved. Try again.';
				return false;
			}
			// Definite 4xx refusal ends the action; next submit gets a new idempotency key.
			this.#clearCommand();
			if (outcome.conflict) {
				this.conflict = true;
				this.confirmingArchive = false;
				this.formError =
					outcome.message ||
					'This connection was updated elsewhere. Reload connections and try again.';
				return false;
			}
			const mapped = outcome.field ? WIRE_FIELDS[outcome.field] : undefined;
			if (mapped) {
				this.fieldErrors = { [mapped]: outcome.message || 'The office refused this value.' };
			} else {
				this.formError = outcome.message || 'The office refused this change.';
			}
			return false;
		} catch {
			if (!live()) return false;
			// Outcome unknown: keep the idempotency key so a retry returns the original answer.
			this.status = 'editing';
			this.activeAction = undefined;
			this.formError = 'The update may not have been saved. Try again.';
			return false;
		} finally {
			if (this.#request === request) this.#request = undefined;
		}
	}

	#buildSaveParams(): Omit<UpdateProviderConnectionParams, 'commandId'> | undefined {
		const trimmedName = this.name.trim();
		const trimmedEndpoint = this.endpointUrl.trim();
		const prevEndpoint = this.connection.endpointUrl ?? '';
		const turns = Number(this.maxConcurrentTurns.trim());

		const params: Omit<UpdateProviderConnectionParams, 'commandId'> = {
			connectionId: this.connection.id,
			expectedVersion: this.connection.revision
		};
		let changed = false;

		if (trimmedName !== this.connection.displayName) {
			params.name = trimmedName;
			changed = true;
		}
		if (trimmedEndpoint !== prevEndpoint) {
			if (trimmedEndpoint === '') {
				params.clearEndpointUrl = true;
			} else {
				params.endpointUrl = trimmedEndpoint;
			}
			changed = true;
		}
		if (turns !== this.connection.maxConcurrentTurns) {
			params.maxConcurrentTurns = turns;
			changed = true;
		}
		if (!this.connection.archived && this.enabled !== this.connection.enabled) {
			params.enabled = this.enabled;
			changed = true;
		}

		return changed ? params : undefined;
	}

	#validate(): Partial<Record<EditConnectionField, string>> {
		const errors: Partial<Record<EditConnectionField, string>> = {};
		const name = this.name.trim();
		if (!name) errors.name = 'Enter a display name.';
		else if (!isValidLine(name)) errors.name = LINE_PROBLEM;

		const endpoint = this.endpointUrl.trim();
		if (endpoint && !isValidEndpointUrl(endpoint)) {
			errors.endpointUrl = ENDPOINT_PROBLEM;
		}

		const turnsRaw = this.maxConcurrentTurns.trim();
		const turns = /^\d+$/.test(turnsRaw) ? Number(turnsRaw) : Number.NaN;
		if (!Number.isInteger(turns) || turns < 1 || turns > MAX_CONCURRENT_TURNS) {
			errors.maxConcurrentTurns = `Enter a whole number from 1 to ${MAX_CONCURRENT_TURNS}.`;
		}
		return errors;
	}
}
