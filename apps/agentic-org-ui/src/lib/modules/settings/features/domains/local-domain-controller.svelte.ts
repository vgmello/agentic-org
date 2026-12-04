import { asRec } from '$lib/platform/http/decode';
import { NotDispatchedError } from '$lib/platform/http/errors';
import { settingsApi, type SettingsApi } from '../../api';
import type { LocalDomainView } from '../../types';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import {
	classifyDomainState,
	describeLocalDomainError,
	safeLocalDomainUrl,
	type LocalDomainState
} from './domain-helpers';

export type LocalDomainApiSlice = Pick<
	SettingsApi,
	'localDomainStatus' | 'localDomainEnable' | 'localDomainDisable'
>;

export interface SwapCompletedNotice {
	action: 'enable' | 'disable';
	targetOrigin?: string;
}

export interface LocalDomainControllerOptions {
	api?: LocalDomainApiSlice;
	pollIntervalMs?: number;
	maxPolls?: number;
	onSessionEnded?: (listener: () => void) => () => void;
	currentOrigin?: () => string | undefined;
}

const DEFAULT_POLL_INTERVAL_MS = 600;
const DEFAULT_MAX_POLLS = 15;

function isStructuredError(error: unknown): boolean {
	if (error instanceof NotDispatchedError) return true;
	const rec = asRec(error);
	return rec?.source === 'api' || rec?.source === 'app';
}

export function createLocalDomainController(options: LocalDomainControllerOptions = {}) {
	const api = options.api ?? settingsApi;
	const pollIntervalMs = options.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS;
	const maxPolls = options.maxPolls ?? DEFAULT_MAX_POLLS;
	const subscribeSessionEnded =
		options.onSessionEnded ?? ((listener) => appSession.onSessionEnded(() => listener()));
	const readCurrentOrigin =
		options.currentOrigin ??
		(() => (typeof location !== 'undefined' ? location.origin : undefined));

	let view = $state.raw<LocalDomainView | undefined>(undefined);
	let loading = $state(false);
	let rechecking = $state(false);
	let mutating = $state<'enable' | 'disable' | null>(null);
	let loadError = $state<string | undefined>(undefined);
	let actionError = $state<string | undefined>(undefined);
	let notAuthorized = $state(false);
	let swapCompleted = $state<SwapCompletedNotice | undefined>(undefined);
	let pollTimedOut = $state(false);
	let savedHttpOrigin = $state<string | undefined>(undefined);
	let lastSwapAction = $state<'enable' | 'disable' | undefined>(undefined);

	let requestGen = 0;
	let currentAbort: AbortController | undefined;
	let pollTimer: ReturnType<typeof setTimeout> | undefined;
	let pollAttempts = 0;
	let activeSwap: 'enable' | 'disable' | undefined;
	let disposed = false;

	function clearPollTimer() {
		if (pollTimer !== undefined) {
			clearTimeout(pollTimer);
			pollTimer = undefined;
		}
	}

	function cancelInFlight() {
		requestGen++;
		clearPollTimer();
		currentAbort?.abort();
		currentAbort = undefined;
	}

	function resetForSessionEnd() {
		cancelInFlight();
		view = undefined;
		loading = false;
		rechecking = false;
		mutating = null;
		loadError = undefined;
		actionError = undefined;
		notAuthorized = false;
		swapCompleted = undefined;
		pollTimedOut = false;
		savedHttpOrigin = undefined;
		lastSwapAction = undefined;
		activeSwap = undefined;
		pollAttempts = 0;
	}

	const unsubscribeSession = subscribeSessionEnded(resetForSessionEnd);

	function rememberHttpOrigin(next: LocalDomainView) {
		if (!next.enabled) {
			const safeActive = safeLocalDomainUrl(next.active_origin);
			if (safeActive?.startsWith('http://')) savedHttpOrigin = safeActive;
		}
	}

	function resolveTargetOrigin(action: 'enable' | 'disable'): string | undefined {
		if (action === 'enable') return safeLocalDomainUrl(view?.origin);
		if (savedHttpOrigin) return savedHttpOrigin;
		const active = safeLocalDomainUrl(view?.active_origin);
		if (active?.startsWith('http://')) return active;
		if (view?.redirect_legacy_port) {
			return safeLocalDomainUrl(`http://127.0.0.1:${view.redirect_legacy_port}`);
		}
		const browserOrigin = safeLocalDomainUrl(readCurrentOrigin());
		return browserOrigin?.startsWith('http://') ? browserOrigin : undefined;
	}

	function schedulePoll(gen: number) {
		clearPollTimer();
		if (disposed || gen !== requestGen) return;
		if (pollAttempts >= maxPolls) {
			pollTimedOut = true;
			activeSwap = undefined;
			return;
		}
		pollTimer = setTimeout(() => {
			pollTimer = undefined;
			void pollStatus(gen);
		}, pollIntervalMs);
	}

	async function pollStatus(parentGen: number) {
		if (disposed || parentGen !== requestGen) return;
		pollAttempts++;
		const controller = new AbortController();
		currentAbort = controller;
		try {
			const next = await api.localDomainStatus(controller.signal);
			if (disposed || parentGen !== requestGen || controller.signal.aborted) return;
			view = next;
			rememberHttpOrigin(next);
			if (next.pending) {
				schedulePoll(parentGen);
			} else {
				activeSwap = undefined;
				pollTimedOut = false;
				pollAttempts = 0;
			}
		} catch (error) {
			if (disposed || parentGen !== requestGen || controller.signal.aborted) return;
			const described = describeLocalDomainError(error, 'Local domain status could not be loaded.');
			if (described.kind === 'not_authorized') {
				notAuthorized = true;
				activeSwap = undefined;
				return;
			}
			// After 202 Accepted, the old listener closes cleanly during the live swap; a transport
			// disconnect here means the swap cut over to the new origin.
			if ((activeSwap || view?.pending) && !isStructuredError(error)) {
				const action = activeSwap ?? (view?.enabled ? 'disable' : 'enable');
				swapCompleted = {
					action,
					targetOrigin: resolveTargetOrigin(action)
				};
				activeSwap = undefined;
				pollTimedOut = false;
				return;
			}
			activeSwap = undefined;
			actionError = described.message;
		}
	}

	function startRequest(): { gen: number; signal: AbortSignal } {
		cancelInFlight();
		loading = false;
		rechecking = false;
		mutating = null;
		const gen = requestGen;
		const controller = new AbortController();
		currentAbort = controller;
		return { gen, signal: controller.signal };
	}

	async function load(mode: 'initial' | 'recheck' = 'initial') {
		if (disposed) return;
		const { gen, signal } = startRequest();
		pollAttempts = 0;
		activeSwap = undefined;
		lastSwapAction = undefined;
		swapCompleted = undefined;
		pollTimedOut = false;
		actionError = undefined;
		notAuthorized = false;

		if (mode === 'initial' && !view) {
			loading = true;
		} else {
			rechecking = true;
		}

		try {
			const next = await api.localDomainStatus(signal);
			if (disposed || gen !== requestGen || signal.aborted) return;
			view = next;
			loadError = undefined;
			rememberHttpOrigin(next);
			if (next.pending) {
				schedulePoll(gen);
			}
		} catch (error) {
			if (disposed || gen !== requestGen || signal.aborted) return;
			const described = describeLocalDomainError(
				error,
				"Couldn't load local domain status. Check that HQ is running, then try again."
			);
			if (described.kind === 'not_authorized') {
				notAuthorized = true;
				loadError = undefined;
				return;
			}
			if (view) {
				actionError = described.message;
			} else {
				loadError = described.message;
			}
		} finally {
			if (!disposed && gen === requestGen) {
				loading = false;
				rechecking = false;
			}
		}
	}

	async function runMutation(action: 'enable' | 'disable') {
		if (disposed || mutating !== null) return;
		const { gen, signal } = startRequest();
		mutating = action;
		actionError = undefined;
		swapCompleted = undefined;
		pollTimedOut = false;
		notAuthorized = false;
		pollAttempts = 0;
		activeSwap = action;
		lastSwapAction = action;

		try {
			const next =
				action === 'enable'
					? await api.localDomainEnable(signal)
					: await api.localDomainDisable(signal);
			if (disposed || gen !== requestGen || signal.aborted) return;
			view = next;
			rememberHttpOrigin(next);
			if (next.pending) {
				schedulePoll(gen);
			} else {
				activeSwap = undefined;
			}
		} catch (error) {
			if (disposed || gen !== requestGen || signal.aborted) return;
			activeSwap = undefined;
			const described = describeLocalDomainError(
				error,
				action === 'enable'
					? 'Local domain could not be enabled. Re-check status and try again.'
					: 'Local domain could not be disabled. Re-check status and try again.'
			);
			if (described.kind === 'not_authorized') {
				notAuthorized = true;
				return;
			}
			actionError = described.message;
		} finally {
			if (!disposed && gen === requestGen) {
				mutating = null;
			}
		}
	}

	const domainState = $derived<LocalDomainState | undefined>(
		view ? classifyDomainState(view) : undefined
	);
	const pendingTargetOrigin = $derived.by(() => {
		if (!view) return undefined;
		const action = lastSwapAction ?? (view.enabled ? 'disable' : 'enable');
		return resolveTargetOrigin(action);
	});

	return {
		get view() {
			return view;
		},
		get domainState() {
			return domainState;
		},
		get pendingTargetOrigin() {
			return pendingTargetOrigin;
		},
		get loading() {
			return loading;
		},
		get rechecking() {
			return rechecking;
		},
		get mutating() {
			return mutating;
		},
		get loadError() {
			return loadError;
		},
		get actionError() {
			return actionError;
		},
		get notAuthorized() {
			return notAuthorized;
		},
		get swapCompleted() {
			return swapCompleted;
		},
		get pollTimedOut() {
			return pollTimedOut;
		},
		load: () => load('initial'),
		recheck: () => load('recheck'),
		enable: () => runMutation('enable'),
		disable: () => runMutation('disable'),
		clearActionError() {
			actionError = undefined;
		},
		dispose() {
			disposed = true;
			cancelInFlight();
			unsubscribeSession();
		}
	};
}
