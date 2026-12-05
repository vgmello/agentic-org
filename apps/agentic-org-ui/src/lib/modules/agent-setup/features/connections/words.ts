// The words the provider connections page shows (T-A328 slice P5). Logic only, so each word is tested.
import type { ConnectionDisplay, OfficeConnectionStatus } from '../../connections-present';
import { PROVIDER_KINDS } from '../../provider-wizard.svelte';
import type { BindingStatus } from '../../setup-readers';

/** One word per readiness value the server sends, plus "Not reported" when it sent none (never read as ready). */
export const READINESS_WORD: Readonly<Record<BindingStatus | 'unreported', string>> = {
	ready: 'Ready',
	auth_expired: 'Sign-in expired',
	unavailable: 'Unavailable',
	unknown: 'Not verified',
	unreported: 'Not reported'
};

export type ReadinessTone = 'ok' | 'owner' | 'bad' | 'neutral';

export const READINESS_TONE: Readonly<Record<BindingStatus | 'unreported', ReadinessTone>> = {
	ready: 'ok',
	auth_expired: 'owner',
	unavailable: 'bad',
	unknown: 'neutral',
	unreported: 'neutral'
};

export const readinessWord = (status: BindingStatus | undefined): string =>
	READINESS_WORD[status ?? 'unreported'];

export const readinessTone = (status: BindingStatus | undefined): ReadinessTone =>
	READINESS_TONE[status ?? 'unreported'];

/** The connection's own readiness: Ready when some office is ready; otherwise the most urgent office state. */
export function overallStatus(
	offices: readonly OfficeConnectionStatus[]
): BindingStatus | undefined {
	for (const status of ['ready', 'auth_expired', 'unavailable', 'unknown'] as const)
		if (offices.some((o) => o.status === status)) return status;
	return undefined;
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** "2 of 3 offices ready", or "Not bound to an office" when no office has a binding. */
export function officesText(offices: readonly OfficeConnectionStatus[]): string {
	if (offices.length === 0) return 'Not bound to an office';
	const ready = offices.filter((o) => o.status === 'ready').length;
	return `${ready} of ${plural(offices.length, 'office', 'offices')} ready`;
}

export const modelsText = (count: number): string => plural(count, 'model', 'models');

/** The label of a provider kind the wizard offers; any other value is shown as the server sent it. */
export function providerLabel(runtimeDriver: string): string {
	return PROVIDER_KINDS.find((k) => k.runtime === runtimeDriver)?.label ?? runtimeDriver;
}

const AUTH_MODE_LABELS: Readonly<Record<string, string>> = {
	subscription_cli: 'Subscription CLI',
	api_key: 'API key',
	oauth: 'OAuth'
};

/** Readable label for a connection's server-reported auth mode. */
export function authModeLabel(authMode: string): string {
	if (!authMode) return 'Not reported';
	return AUTH_MODE_LABELS[authMode] ?? authMode;
}

/** A–Z by name, so a reload never reshuffles rows. */
export const sortConnections = (list: readonly ConnectionDisplay[]): ConnectionDisplay[] =>
	[...list].sort((a, b) => a.displayName.localeCompare(b.displayName) || a.id.localeCompare(b.id));
