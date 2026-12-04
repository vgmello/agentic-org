import type { AppSessionState } from '$lib/platform/auth/app-session.svelte';
import { viewerAccess } from '$lib/platform/auth/viewer-role';
import type { OrgSnapshot } from '$lib/proto';

/** Transcripts require a signed-in owner confirmed by the organization snapshot. */
export function canReadSessionLog(
	state: AppSessionState,
	organizationId: string,
	snapshot: OrgSnapshot | null | undefined
): boolean {
	if (state.kind !== 'signed-in' || !snapshot) return false;
	return viewerAccess(state, organizationId, snapshot).owner;
}
