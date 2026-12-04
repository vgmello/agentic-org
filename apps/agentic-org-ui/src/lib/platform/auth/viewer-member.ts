import type { OrgSnapshot } from '$lib/proto';
import type { AppSessionState } from './app-session.svelte';

/**
 * The organization member the signed-in caller is: the employee the session links to in this organization.
 * Local authless mode has no account, so its one operator is the owner. Unknown until a session and (for authless)
 * the organization snapshot are known. The mocked e2e composition replaces this file (e2e/fakes/viewer-member.ts).
 */
export function viewerMemberId(
	state: AppSessionState,
	organizationId: string,
	snapshot: OrgSnapshot | null | undefined
): string | undefined {
	if (state.kind !== 'signed-in') return undefined;
	if (state.authless) return snapshot?.members.find((m) => m.owner)?.id;
	return state.session.organizations.find((o) => o.org_id === organizationId)?.employee_id;
}
