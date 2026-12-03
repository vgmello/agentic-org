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
