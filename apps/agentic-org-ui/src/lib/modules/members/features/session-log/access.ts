import type { AppSessionState } from '$lib/platform/auth/app-session.svelte';
import { viewerAccess } from '$lib/platform/auth/viewer-role';
import type { OrgSnapshot } from '$lib/proto';

/** Transcripts require a verified signed-in owner or administrator, never authless inference. */
export function canReadSessionLog(
	state: AppSessionState,
	organizationId: string,
	snapshot: OrgSnapshot | null | undefined
): boolean {
	if (state.kind !== 'signed-in' || state.authless) return false;
	const access = viewerAccess(state, organizationId, snapshot);
	return access.owner || access.administrator;
}
