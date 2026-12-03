import type { OrgSnapshot } from '$lib/proto';
import type { AppSessionState } from './app-session.svelte';

export type ViewerRole = 'owner' | 'administrator' | 'member';

/**
 * The signed-in caller's role in one organization, from the session and the organization's structure:
 * the owner is the member the session links to who holds `owner`; the administrator is the instance's
 * `admin` account. Local authless mode has no account, so its one operator is the owner. Everyone else,
 * and anyone not yet known, is a plain member (UI honesty only: the server enforces).
 */
export function viewerRole(
	state: AppSessionState,
	organizationId: string,
	snapshot: OrgSnapshot | null | undefined
): ViewerRole {
	if (state.kind !== 'signed-in') return 'member';
	if (state.authless) return 'owner';
	const employeeId = state.session.organizations.find(
		(o) => o.org_id === organizationId
	)?.employee_id;
	const isOwner = !!employeeId && !!snapshot?.members.some((m) => m.id === employeeId && m.owner);
	if (isOwner) return 'owner';
	return state.session.admin ? 'administrator' : 'member';
}

export const canManageMembers = (role: ViewerRole) => role !== 'member';
export const roleLabel = (role: ViewerRole) =>
	role === 'owner' ? 'Owner' : role === 'administrator' ? 'Administrator' : 'Member';
