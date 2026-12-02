import { bindAttachmentsRuntime } from '../http/attachments-runtime';
import { createOperationClock, formatUuidV7 } from '../http/clock';
import { createEventStreamClient } from '../http/events';
import { createAuthlessJsonHttp, createGatewayPublicHttp, createJsonHttp } from '../http/json-http';
import type { AccessView } from '../http/wire';
import { createSessionController, type SessionState } from './session-controller';
import { createSessionGateway } from './session-gateway';
import { createSessionStore } from './session-store';

export type AppSessionState = SessionState | { kind: 'loading' } | { kind: 'unreachable' };
type Controller = ReturnType<typeof createSessionController>;

const LIMITS = {
	timeoutMs: 15_000,
	maxRequestBytes: 256 * 1024,
	maxResponseBytes: 1024 * 1024
} as const;

/**
 * The browser composition of the session controller: same-origin HTTP, IndexedDB, Web Locks
 * and BroadcastChannel (ADR-0013, ADR-0033, ADR-0034, auth/README.md). Views only; the proof
 * stays in the controller.
 */
function compose() {
	let state = $state<AppSessionState>({ kind: 'loading' });
	let access = $state<AccessView>({ auth_enabled: true, listen_scheme: 'unknown' });
	const hasSessionPair = $derived(state.kind === 'signed-in' && !state.authless);
	let controller: Controller | undefined;
	let booted: Promise<void> | undefined;
	let operationClock: ReturnType<typeof createOperationClock> | undefined;
	let activeCaller: string | undefined;
	let sessionGeneration = $state(0);
	let sessionEndedListeners: ((caller: string | undefined) => void)[] = [];
	let stateListeners: ((next: AppSessionState) => void)[] = [];
	function callerOf(next: AppSessionState): string | undefined {
		return next.kind === 'signed-in'
			? `${next.session.instance_id}:${next.session.account.id}`
			: undefined;
	}
	function notifySessionEnded(caller: string | undefined) {
		sessionGeneration++;
		for (const listener of [...sessionEndedListeners]) {
			try {
				listener(caller);
			} catch {
				/* Keep auth state transitions isolated from listener failures. */
			}
		}
	}
	function get(): Controller {
		if (controller) return controller;
		const options = { origin: location.origin, ...LIMITS };
		const http = createJsonHttp(options);
		const authlessHttp = createAuthlessJsonHttp(options);
		const eventStream = createEventStreamClient({ origin: location.origin });
		controller = createSessionController({
			store: createSessionStore(indexedDB),
			gateway: createSessionGateway(createGatewayPublicHttp(options), http, authlessHttp),
			http,
			authlessHttp,
			eventStream,
			locks: navigator.locks,
			channel: new BroadcastChannel('org-session'),
			now: () => Date.now(),
			changed: (next) => {
				const previousCaller = activeCaller;
				const nextCaller = callerOf(next);
				state = next;
				if (next.kind === 'signed-in') {
					if (previousCaller && nextCaller && previousCaller !== nextCaller) {
						notifySessionEnded(previousCaller);
					}
					activeCaller = nextCaller;
					if (typeof next.session.server_time_ms === 'number') {
						const clock = createOperationClock();
						clock.synchronize(next.session.server_time_ms);
						operationClock = clock;
					} else {
						operationClock = undefined;
					}
				} else {
					if (next.kind === 'signed-out' && previousCaller) {
						notifySessionEnded(previousCaller);
						activeCaller = undefined;
					}
					operationClock = undefined;
				}
				// Last, so listeners see the settled caller and session generation.
				for (const listener of [...stateListeners]) {
					try {
						listener(next);
					} catch {
						/* One listener's failure must not skip the others. */
					}
				}
			},
			accessChanged: (next) => {
				access = next;
			}
		});
		return controller;
	}
	return {
		get state() {
			return state;
		},
		get callerScope() {
			return callerOf(state);
		},
		/** Increments on explicit sign-out or account switch (unchanged across same-account reauth). */
		get sessionGeneration() {
			return sessionGeneration;
		},
		get access() {
			return access;
		},
		get authEnabled() {
			return access.auth_enabled;
		},
		get listenScheme() {
			return access.listen_scheme;
		},
		/** True when a full signed-in browser session pair (cookie + proof) is active (false in local authless mode). */
		get hasSessionPair() {
			return hasSessionPair;
		},
		/** Fires when the active caller signs out or switches account (not during same-account reauth). */
		onSessionEnded(listener: (caller: string | undefined) => void): () => void {
			if (!sessionEndedListeners.includes(listener)) sessionEndedListeners.push(listener);
			return () => {
				sessionEndedListeners = sessionEndedListeners.filter((entry) => entry !== listener);
			};
		},
		/** Told of every published state, reauth republishes included. Returns the way to stop. */
		onStateChanged(listener: (next: AppSessionState) => void): () => void {
			if (!stateListeners.includes(listener)) stateListeners.push(listener);
			return () => {
				stateListeners = stateListeners.filter((entry) => entry !== listener);
			};
		},
		controller: get,
		patch: (path: string, body: unknown, signal?: AbortSignal) => get().patch(path, body, signal),
		uploadAttachment: (request: Parameters<Controller['uploadAttachment']>[0]) =>
			get().uploadAttachment(request),
		downloadAttachment: (request: Parameters<Controller['downloadAttachment']>[0]) =>
			get().downloadAttachment(request),
		/** Mints a canonical lowercase UUIDv7 calibrated immediately on sign-in/refresh. */
		newOperationId(): string {
			if (operationClock) return operationClock.newId();
			return formatUuidV7(Date.now(), globalThis.crypto.getRandomValues(new Uint8Array(10)));
		},
		/** Boots once per page load; later callers share the result. A failed boot can be retried. */
		boot(retry = false): Promise<void> {
			if (!booted || retry) {
				state = { kind: 'loading' };
				booted = get()
					.boot()
					.catch(() => {
						state = { kind: 'unreachable' };
					});
			}
			return booted;
		}
	};
}

export const appSession = compose();

bindAttachmentsRuntime({
	read: (path, signal) => appSession.controller().read(path, signal),
	submit: (path, body, signal) => appSession.controller().submit(path, body, signal),
	patch: (path, body, signal) => appSession.patch(path, body, signal),
	uploadAttachment: (req) => appSession.uploadAttachment(req),
	downloadAttachment: (req) => appSession.downloadAttachment(req),
	newOperationId: () => appSession.newOperationId(),
	hasSessionPair: () => appSession.hasSessionPair,
	onSessionEnded: (listener) => appSession.onSessionEnded(listener)
});
