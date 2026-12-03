// The provider wizard's state (T-A328 slice P3): Provider → Details → Review, then one create call. Logic only: no
// view yet. There is no Authenticate or Verify step because the server takes no credential and can't verify a
// connection yet (TASK-416), so this controller holds no secret: it always asks for `subscription_cli`, where the
// runtime signs in on the office host.
//
// Idempotency (docs/architecture/identity-and-idempotency.md): one command ID per user action, kept for every retry
// of an unconfirmed submit. The office returns the created connection's id.
// shortcut: the wire still requires client-chosen connection_id/default_profile_id; remove when the backend mints them (TASK-421, raised with @backend-lead).
//
// Validation mirrors `check_provider_fields` in crates/org-office/src/organization/features/agent_lifecycle.rs.
import { newId } from '$lib/modules/organization/commands';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import type { GatewayReply } from '$lib/platform/http/gateway-errors';

export type WizardStep = 'provider' | 'details' | 'review';
export const WIZARD_STEPS: readonly WizardStep[] = ['provider', 'details', 'review'];

/** What the server supports today: `KNOWN_CLI_RUNTIMES` in crates/org-proto/src/runtimes.rs. */
export const PROVIDER_KINDS = [
	{ runtime: 'claude', label: 'Claude Code', providerType: 'anthropic' },
	{ runtime: 'codex', label: 'Codex CLI', providerType: 'openai' },
	{ runtime: 'agy', label: 'Antigravity CLI', providerType: 'google' },
	{ runtime: 'gemini', label: 'Gemini CLI', providerType: 'google' },
	{ runtime: 'kimi', label: 'Kimi Code CLI', providerType: 'moonshot' },
	{ runtime: 'pi', label: 'Pi ACP', providerType: 'pi' }
] as const;
export type ProviderKind = (typeof PROVIDER_KINDS)[number]['runtime'];

export type WizardField =
	'kind' | 'name' | 'key' | 'subscriptionIdentity' | 'endpointUrl' | 'maxConcurrentTurns';

/** The step each field is edited on. */
export const FIELD_STEP: Readonly<Record<WizardField, WizardStep>> = {
	kind: 'provider',
	name: 'details',
	key: 'details',
	subscriptionIdentity: 'details',
	endpointUrl: 'details',
	maxConcurrentTurns: 'details'
};

const WIRE_FIELDS: Readonly<Record<string, WizardField>> = {
	provider_type: 'kind',
	runtime_driver: 'kind',
	name: 'name',
	key: 'key',
	subscription_identity: 'subscriptionIdentity',
	endpoint_url: 'endpointUrl',
	max_concurrent_turns: 'maxConcurrentTurns'
};

export type WizardStatus = 'editing' | 'submitting' | 'created';

export interface ProviderWizardDeps {
	submit(path: string, body: unknown, signal?: AbortSignal): Promise<GatewayReply>;
	newId(): string;
}

const defaultDeps: ProviderWizardDeps = {
	submit: (path, body, signal) => appSession.controller().submit(path, body, signal),
	newId
};

// The server's `records::is_line` (crates/org-office/src/organization/records.rs) with MAX_TEXT_CHARS = 200: one
// non-empty line, no control or invisible characters. Values are trimmed before sending, so only length and
// characters are checked here.
const MAX_TEXT_CHARS = 200;
// isHidden is `char::is_control` (Cc: U+0000-001F, U+007F-009F) plus `org_docs::is_invisible_or_break`
// (crates/org-docs/src/lib.rs). Keep the ranges identical to that function. U+200C-200F stay allowed:
// emoji sequences (ZWJ) and Persian, Indic and mixed-direction text need them.
const isHidden = (c: number) =>
	c <= 0x1f ||
	(c >= 0x7f && c <= 0x9f) ||
	c === 0x115f ||
	c === 0x1160 ||
	c === 0x180e ||
	c === 0x200b ||
	c === 0x2028 ||
	c === 0x2029 ||
	(c >= 0x202a && c <= 0x202e) ||
	(c >= 0x2060 && c <= 0x2064) ||
	(c >= 0x2066 && c <= 0x206f) ||
	c === 0x3164 ||
	c === 0xfeff ||
	c === 0xffa0 ||
	(c >= 0xfff9 && c <= 0xfffb) ||
	(c >= 0xe0000 && c <= 0xe007f) ||
	(c >= 0xe0100 && c <= 0xe01ef);
const isLine = (text: string) => {
	const chars = [...text];
	return (
		chars.length > 0 &&
		chars.length <= MAX_TEXT_CHARS &&
		!chars.some((c) => isHidden(c.codePointAt(0) ?? 0))
	);
};
// agent_lifecycle.rs: max_concurrent_turns must be between 1 and 1000.
const MAX_TURNS = 1000;
const LINE_PROBLEM = `Use a single line of at most ${MAX_TEXT_CHARS} characters.`;

interface Attempt {
	commandId: string;
	connectionId: string;
	profileId: string;
}

export class ProviderWizard {
	step = $state<WizardStep>('provider');
	status = $state<WizardStatus>('editing');
	kind = $state<ProviderKind | ''>('');
	name = $state('');
	key = $state('');
	subscriptionIdentity = $state('');
	endpointUrl = $state('');
	maxConcurrentTurns = $state('1');
	/** Per-field problems, in words: from validation or from the server's `field`. */
	fieldErrors = $state<Partial<Record<WizardField, string>>>({});
	/** A refusal that names no field, or an unconfirmed outcome. */
	formError = $state<string | undefined>();
	/** The office-minted id of the created connection. */
	createdId = $state<string | undefined>();

	#deps: ProviderWizardDeps;
	#organizationId: () => string;
	#attempt: Attempt | undefined;
	#request: AbortController | undefined;
	#stopSessionEnd: () => void;

	constructor(organizationId: () => string, deps: ProviderWizardDeps = defaultDeps) {
		this.#organizationId = organizationId;
		this.#deps = deps;
		this.#stopSessionEnd = appSession.onSessionEnded(() => this.#abort());
	}

	/** The idempotency key of the submit in progress or awaiting a retry; none before a submit or after it ended. */
	get commandId(): string | undefined {
		return this.#attempt?.commandId;
	}

	get stepIndex(): number {
		return WIZARD_STEPS.indexOf(this.step);
	}

	get canGoBack(): boolean {
		return this.status === 'editing' && this.stepIndex > 0;
	}

	back(): void {
		if (this.canGoBack) this.step = WIZARD_STEPS[this.stepIndex - 1];
	}

	/** Next validates the current step; Review is reached only with every required field valid. */
	next(): boolean {
		if (this.status !== 'editing' || this.step === 'review') return false;
		const errors = this.#validate(this.step);
		this.fieldErrors = errors;
		if (Object.keys(errors).length) return false;
		this.step = WIZARD_STEPS[this.stepIndex + 1];
		return true;
	}

	/** Creates the connection. A submit already running is cancelled and superseded by this one. */
	async submit(): Promise<boolean> {
		if (this.status === 'created') return false;
		const invalid = this.#firstInvalidStep();
		if (invalid) {
			this.step = invalid.step;
			this.fieldErrors = invalid.errors;
			return false;
		}
		this.#request?.abort();
		const request = new AbortController();
		this.#request = request;
		const attempt = (this.#attempt ??= {
			commandId: this.#deps.newId(),
			connectionId: this.#deps.newId(),
			profileId: this.#deps.newId()
		});
		this.status = 'submitting';
		this.formError = undefined;
		this.fieldErrors = {};
		const live = () => this.#request === request && !request.signal.aborted;
		try {
			const reply = await this.#deps.submit(
				`/api/v1/organizations/${encodeURIComponent(this.#organizationId())}/provider-connections`,
				this.#body(attempt),
				request.signal
			);
			if (!live()) return false;
			return this.#settle(reply);
		} catch {
			if (!live()) return false;
			// Outcome unknown: the same key is kept, so a retry returns the original answer.
			this.status = 'editing';
			this.formError = 'The connection may not have been created. Try again.';
			return false;
		} finally {
			if (this.#request === request) this.#request = undefined;
		}
	}

	/** Aborts a submit in flight; the view calls it on unmount. */
	dispose(): void {
		this.#abort();
		this.#stopSessionEnd();
	}

	#abort(): void {
		const request = this.#request;
		this.#request = undefined;
		request?.abort();
		// Nothing was confirmed: keep the key for a retry, but never sit in `submitting` with no call behind it.
		if (this.status === 'submitting') this.status = 'editing';
	}

	#settle(reply: GatewayReply): boolean {
		if (reply.status === 200 || reply.status === 201) {
			const id = createdId(reply.body);
			if (id) {
				this.createdId = id;
				this.status = 'created';
				this.#attempt = undefined;
				return true;
			}
			this.status = 'editing';
			this.formError = 'The connection may not have been created. Try again.';
			return false;
		}
		const error = wireError(reply.body);
		const definite =
			reply.status >= 400 && reply.status < 500 && reply.status !== 408 && reply.status !== 429;
		this.status = 'editing';
		if (!definite) {
			this.formError = error.message || 'The connection may not have been created. Try again.';
			return false;
		}
		// A definite refusal ends the action: a corrected resubmit is a new action with a new key.
		this.#attempt = undefined;
		const field = error.field ? WIRE_FIELDS[error.field] : undefined;
		if (field) {
			this.fieldErrors = { [field]: error.message || 'The office refused this value.' };
			this.step = FIELD_STEP[field];
		} else {
			this.formError = error.message || 'The office refused the connection.';
		}
		return false;
	}

	#body(attempt: Attempt): Record<string, unknown> {
		const kind = PROVIDER_KINDS.find((k) => k.runtime === this.kind);
		const identity = this.subscriptionIdentity.trim();
		const endpoint = this.endpointUrl.trim();
		return {
			command_id: attempt.commandId,
			connection_id: attempt.connectionId,
			default_profile_id: attempt.profileId,
			key: this.key.trim(),
			name: this.name.trim(),
			provider_type: kind?.providerType,
			auth_mode: 'subscription_cli',
			runtime_driver: kind?.runtime,
			...(identity ? { subscription_identity: identity } : {}),
			...(endpoint ? { endpoint_url: endpoint } : {}),
			max_concurrent_turns: Number(this.maxConcurrentTurns)
		};
	}

	#firstInvalidStep():
		{ step: WizardStep; errors: Partial<Record<WizardField, string>> } | undefined {
		for (const step of WIZARD_STEPS) {
			const errors = this.#validate(step);
			if (Object.keys(errors).length) return { step, errors };
		}
		return undefined;
	}

	#validate(step: WizardStep): Partial<Record<WizardField, string>> {
		const errors: Partial<Record<WizardField, string>> = {};
		if (step === 'provider' && !PROVIDER_KINDS.some((k) => k.runtime === this.kind))
			errors.kind = 'Choose a provider.';
		if (step === 'details') {
			if (!this.name.trim()) errors.name = 'Enter a display name.';
			else if (!isLine(this.name.trim())) errors.name = LINE_PROBLEM;
			if (!this.key.trim()) errors.key = 'Enter a key.';
			else if (!isLine(this.key.trim())) errors.key = LINE_PROBLEM;
			// The wizard always asks for `subscription_cli`, which the server refuses without an identity.
			if (!this.subscriptionIdentity.trim())
				errors.subscriptionIdentity = 'Enter the subscription identity the runtime signs in with.';
			else if (!isLine(this.subscriptionIdentity.trim()))
				errors.subscriptionIdentity = LINE_PROBLEM;
			const turns = Number(this.maxConcurrentTurns);
			if (!Number.isInteger(turns) || turns < 1 || turns > MAX_TURNS)
				errors.maxConcurrentTurns = `Enter a whole number from 1 to ${MAX_TURNS}.`;
		}
		return errors;
	}
}

function wireError(body: unknown): { code?: string; field?: string; message: string } {
	const root = body && typeof body === 'object' ? (body as Record<string, unknown>) : {};
	const err =
		root.error && typeof root.error === 'object' ? (root.error as Record<string, unknown>) : {};
	return {
		code: typeof err.code === 'string' ? err.code : undefined,
		field: typeof err.field === 'string' ? err.field : undefined,
		message: typeof err.message === 'string' ? err.message : ''
	};
}

function createdId(body: unknown): string | undefined {
	const root = body && typeof body === 'object' ? (body as Record<string, unknown>) : {};
	const result =
		root.result && typeof root.result === 'object' ? (root.result as Record<string, unknown>) : {};
	return typeof result.id === 'string' && result.id ? result.id : undefined;
}
