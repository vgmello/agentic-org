import type { createEventStreamClient, EventStreamHandlers, Subscription } from '../http/events';
import type { EventStreamAuthContext } from './event-stream-manager';
import type { GatewayReply } from '../http/gateway-errors';
import type { AuthlessJsonHttpRequest } from '../http/json-http';
import { readJsonObject, readResponse } from '../http/wire';
import type { AccessView, SessionGateway, SessionView } from './session-gateway';
import type { SessionRecord } from './session-record';

/** The API and this page disagree on the contract version: the page must reload (§4a.3 "Page out of date"). */
export class UpdateRequiredError extends Error {
	constructor() {
		super('Gateway update required');
		this.name = 'UpdateRequiredError';
	}
}

export type SessionState =
	| { kind: 'signed-out'; reason?: 'ended' | 'signed-out' | 'changed-account'; login?: string }
	| { kind: 'update-required' }
	| {
			kind: 'signed-in';
			session: SessionView;
			reauth?: 'session_ended' | 'unknown';
			/** Present only when local HQ serves plain HTTP without authentication (ADR-0034). */
			authless?: true;
	  };

export type ControllerGateway = Pick<
	SessionGateway,
	'version' | 'signIn' | 'register' | 'get' | 'refresh' | 'signOut'
> &
	Partial<
		Pick<
			SessionGateway,
			| 'access'
			| 'getLocal'
			| 'enableAuth'
			| 'enableTls'
			| 'decideCliApproval'
			| 'registerSignIn'
			| 'inspectLink'
			| 'setPassword'
			| 'changePassword'
		>
	>;

export const DEFAULT_ACCESS: AccessView = Object.freeze({
	auth_enabled: true,
	listen_scheme: 'unknown'
});

/**
 * Sign-out refusals that prove the host no longer holds this browser's session. Only an
 * unauthenticated 401 does: a 503 may come before dispatch, and the host deletes the stored
 * record first, so an unavailable reply leaves the session in place (ADR-0013, SIGN-29).
 */
export const SIGN_OUT_ENDED: ReadonlySet<number> = new Set([401]);

export type SessionSendRequest = AuthlessJsonHttpRequest;

export function createSessionJsonRequests(
	send: (request: SessionSendRequest) => Promise<GatewayReply>
) {
	return {
		read(
			path: string,
			signal?: AbortSignal,
			options?: Pick<SessionSendRequest, 'retainRefusalOnCancel'>
		) {
			return send({
				method: 'GET',
				path,
				signal,
				...(options?.retainRefusalOnCancel === true ? { retainRefusalOnCancel: true } : {})
			});
		},
		submit: createSessionSubmit(send)
	};
}

function createSessionSubmit(send: (request: SessionSendRequest) => Promise<GatewayReply>) {
	return (
		path: string,
		body: unknown,
		signal?: AbortSignal,
		options?: Pick<SessionSendRequest, 'retainRefusalOnCancel'>
	) =>
		send({
			method: 'POST',
			path,
			body,
			signal,
			...(options?.retainRefusalOnCancel === true ? { retainRefusalOnCancel: true } : {})
		});
}

export const sameAccount = (a: SessionRecord, b: SessionRecord) =>
	a.instance_id === b.instance_id && a.account_id === b.account_id;

export const matches = (view: SessionView, record: SessionRecord) =>
	view.instance_id === record.instance_id && view.account.id === record.account_id;

export function readSessionErrorReason(body: unknown): 'session_ended' | 'unknown' | undefined {
	try {
		const parsed = readResponse(body, readJsonObject);
		if ('error' in parsed) return parsed.error.session_reason;
	} catch {
		/* Untrusted error payload. */
	}
	return undefined;
}

/**
 * Loads the multiplexed SSE manager lazily on first `subscribeEvents()` so onboarding and
 * first-paint shell bundles carry zero SSE multiplexer bytes until live feeds actually open.
 */
export function createLazyEventStreamManager(
	eventStream: ReturnType<typeof createEventStreamClient> | undefined,
	auth: EventStreamAuthContext
) {
	let epoch = 0;
	let loaded:
		ReturnType<typeof import('./event-stream-manager').createEventStreamManager> | undefined;
	let loading: Promise<typeof import('./event-stream-manager')> | undefined;

	return Object.freeze({
		subscribe(subscriptions: readonly Subscription[], handlers: EventStreamHandlers): () => void {
			if (!eventStream || auth.isDisposed() || !auth.isSignedIn() || !subscriptions.length) {
				return () => {};
			}
			if (loaded) return loaded.subscribe(subscriptions, handlers);
			const myEpoch = epoch;
			let stopped = false;
			let realStop: (() => void) | undefined;
			loading ??= import('./event-stream-manager');
			void loading.then(
				(mod) => {
					loaded ??= mod.createEventStreamManager(eventStream, auth);
					if (stopped || auth.isDisposed() || myEpoch !== epoch) return;
					realStop = loaded.subscribe(subscriptions, handlers);
				},
				() => {
					loading = undefined;
				}
			);
			return () => {
				stopped = true;
				realStop?.();
			};
		},
		closeAll() {
			epoch++;
			loaded?.closeAll();
		}
	});
}
