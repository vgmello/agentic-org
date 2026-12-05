import type { ProfileConnectionDisplay } from '../../profiles-present';

export type ConnectionStatusKind =
	'ready' | 'auth_expired' | 'unavailable' | 'not_reported' | 'disabled' | 'missing';

/** The word shown for each status. Status is always words plus a shape, never colour alone. */
export const STATUS_WORD: Record<ConnectionStatusKind, string> = {
	ready: 'Ready',
	auth_expired: 'Sign-in expired',
	unavailable: 'Unavailable',
	not_reported: 'Not reported',
	disabled: 'Disabled',
	missing: 'Missing'
};

export function connectionStatus(c: ProfileConnectionDisplay): ConnectionStatusKind {
	if (!c.known) return 'missing';
	if (!c.enabled) return 'disabled';
	if (c.ready) return 'ready';
	return c.readiness === 'auth_expired' || c.readiness === 'unavailable'
		? c.readiness
		: 'not_reported';
}

export function readyCountText(ready: number, total: number): string {
	return `${ready} of ${total} ${total === 1 ? 'connection' : 'connections'} ready`;
}

const PROVIDER_LABELS: Readonly<Record<string, string>> = {
	anthropic: 'Anthropic',
	openai: 'OpenAI',
	google: 'Google',
	moonshot: 'Moonshot',
	pi: 'Pi'
};

const PROTOCOL_LABELS: Readonly<Record<string, string>> = {
	stream_json: 'Stream JSON',
	app_server: 'App Server',
	acp: 'ACP'
};

export function providerTypeLabel(providerType: string): string {
	const key = providerType.trim().toLowerCase();
	return PROVIDER_LABELS[key] ?? providerType;
}

export function protocolLabel(protocol: string): string {
	const key = protocol.trim().toLowerCase();
	return PROTOCOL_LABELS[key] ?? protocol;
}

export function installedCountText(installed: number, total: number): string {
	return `${installed} of ${total} ${total === 1 ? 'runtime' : 'runtimes'} installed`;
}
