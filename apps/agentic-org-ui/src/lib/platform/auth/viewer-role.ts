import type { Member, OrgSnapshot } from '$lib/proto';
import type { AppSessionState } from './app-session.svelte';
import { viewerMemberId } from './viewer-member';

/**
 * What the signed-in caller may start, by the server's rules (UI honesty only: the server enforces):
 * - add a person: the organization owner only, with no administrator exception;
 * - hire an agent: the owner, or a lead of a team (a lead of a team above it may hire into it);
 * - pause, offboard or edit an agent: the owner, or a person leading a team above it (`canManageAgent`).
 */
export function isOwner(snapshot: OrgSnapshot | null | undefined, memberId: string | undefined) {
	return !!memberId && !!snapshot?.members.some((m) => m.id === memberId && m.owner);
}

export const canAddPerson = isOwner;

/** With `teamId`: may hire into that team (the owner, or a lead of it or of an ancestor). Without: into any team. */
export function canHire(
	snapshot: OrgSnapshot | null | undefined,
	memberId: string | undefined,
	teamId?: string
): boolean {
	if (!snapshot || !memberId) return false;
	if (isOwner(snapshot, memberId)) return true;
	if (!teamId) return snapshot.teams.some((t) => t.lead_member_id === memberId);
	const seen = new Set<string>();
	for (
		let team = snapshot.teams.find((t) => t.id === teamId);
		team && !seen.has(team.id);
		team = snapshot.teams.find((t) => t.id === team?.owner_team_id)
	) {
		if (team.lead_member_id === memberId) return true;
		seen.add(team.id);
	}
	return false;
}

/**
 * May the viewer pause, resume, offboard or edit this agent? The server's `may_manage_employee`
 * (crates/org-office authority.rs): the owner; for a built-in agent the owner alone; otherwise a person leading the
 * agent's home team or a team above it. An agent that leads its own home team is managed from the team above only.
 */
export function canManageAgent(
	snapshot: OrgSnapshot | null | undefined,
	memberId: string | undefined,
	agent: Pick<Member, 'id' | 'kind' | 'home_team_id' | 'builtin_key'>
): boolean {
	if (!snapshot || !memberId || agent.kind !== 'agent') return false;
	if (isOwner(snapshot, memberId)) return true;
	if (agent.builtin_key) return false;
	if (!snapshot.members.some((m) => m.id === memberId && m.kind === 'person')) return false;
	const home = snapshot.teams.find((t) => t.id === agent.home_team_id);
	if (!home) return false;
	const from = home.lead_member_id === agent.id ? home.owner_team_id : home.id;
	return from !== undefined && canHire(snapshot, memberId, from);
}

export interface ViewerAccess {
	owner: boolean;
	/** The instance's administrator account (not necessarily the owner). */
	administrator: boolean;
	canAddPerson: boolean;
	canHire: (teamId?: string) => boolean;
	/** The role in the account menu: Owner only for the owner. Undefined until the organization snapshot is known. */
	label: 'Owner' | 'Administrator' | 'Member' | undefined;
}

/** The one place every surface asks: from the session and the organization's structure. */
export function viewerAccess(
	state: AppSessionState,
	organizationId: string,
	snapshot: OrgSnapshot | null | undefined
): ViewerAccess {
	const id = viewerMemberId(state, organizationId, snapshot);
	const owner = isOwner(snapshot, id);
	const administrator = state.kind === 'signed-in' && !state.authless && state.session.admin;
	return {
		owner,
		administrator,
		canAddPerson: canAddPerson(snapshot, id),
		canHire: (teamId) => canHire(snapshot, id, teamId),
		label: !snapshot ? undefined : owner ? 'Owner' : administrator ? 'Administrator' : 'Member'
	};
}

/** The account menu's text: "You · Owner", or just "You" while the role is unknown. */
export function accountMenuText(role: ViewerAccess['label']): string {
	return role ? `You · ${role}` : 'You';
}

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
