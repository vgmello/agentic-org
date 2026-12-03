import type { ProfileConnectionDisplay } from '../../profiles-present';

export type ConnectionStatusKind = 'ready' | 'not_ready' | 'disabled' | 'missing';

/** The word shown for each status. Status is always words plus a shape, never colour alone. */
export const STATUS_WORD: Record<ConnectionStatusKind, string> = {
	ready: 'Ready',
	not_ready: 'Not ready',
	disabled: 'Disabled',
	missing: 'Missing'
};

export function connectionStatus(c: ProfileConnectionDisplay): ConnectionStatusKind {
	if (!c.known) return 'missing';
	if (!c.enabled) return 'disabled';
	return c.ready ? 'ready' : 'not_ready';
}

export function readyCountText(ready: number, total: number): string {
	return `${ready} of ${total} ${total === 1 ? 'connection' : 'connections'} ready`;
}
