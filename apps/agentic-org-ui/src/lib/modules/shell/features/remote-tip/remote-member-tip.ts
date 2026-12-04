import {
	PRESENCE_TONE,
	PRESENCE_WORD,
	type ExternalSessionSummary,
	type LeaseState,
	type PresenceId,
	type PresenceTone
} from '$lib/platform/workspace/presence';
import type { OrgSnapshot } from '$lib/proto';

export interface RemoteMemberCardData {
	memberId: string;
	presenceLabel: string;
	presenceTone: PresenceTone;
	teamNames: string[];
	projectNames: string[];
	focusTaskKey?: string;
	modeText: string;
	officeText: string;
	leaseText: string;
	leaseTone: 'ok' | 'warn' | 'bad';
}

export interface ViewportRect {
	left: number;
	top: number;
	right: number;
	bottom: number;
	width: number;
	height: number;
}

export interface TooltipPlacement {
	left: number;
	top: number;
}

const PAD = 10;
const GAP = 8;

function formatShortDuration(ms: number): string {
	const totalMins = Math.max(0, Math.floor(ms / 60_000));
	if (totalMins < 1) return '<1 min';
	if (totalMins < 60) return `${totalMins} min`;
	const hours = Math.floor(totalMins / 60);
	const mins = totalMins % 60;
	return mins > 0 ? `${hours} h ${mins} min` : `${hours} h`;
}

function formatExpiryDate(iso: string): string {
	return new Date(iso).toLocaleString(undefined, {
		day: 'numeric',
		month: 'short',
		hour: '2-digit',
		minute: '2-digit',
		hourCycle: 'h23'
	});
}

/** Human-readable lease state + expiry string matching v6 prototype remote-tip.js. */
export function formatLeaseDetail(
	leaseState: LeaseState,
	leaseExpiresAt: string,
	now = Date.now()
): string {
	const parsed = Date.parse(leaseExpiresAt);
	const valid = Number.isFinite(parsed);
	if (leaseState === 'expired') {
		return valid ? `Expired · ${formatExpiryDate(leaseExpiresAt)}` : 'Expired';
	}
	if (!valid) {
		return leaseState === 'expiring' ? 'Expiring soon' : 'Active';
	}
	const remaining = parsed - now;
	if (leaseState === 'expiring') {
		return remaining > 0
			? `Expiring · ${formatShortDuration(remaining)} left`
			: `Expiring · ${formatExpiryDate(leaseExpiresAt)}`;
	}
	if (remaining > 0 && remaining < 24 * 3_600_000) {
		return `Active · expires in ${formatShortDuration(remaining)}`;
	}
	return `Active · expires ${formatExpiryDate(leaseExpiresAt)}`;
}

export function leaseStateTone(leaseState: LeaseState): 'ok' | 'warn' | 'bad' {
	if (leaseState === 'expiring') return 'warn';
	if (leaseState === 'expired') return 'bad';
	return 'ok';
}

/** Collects a member's home team and any teams they lead (deduplicated, home team first). */
function resolveMemberTeams(
	memberId: string,
	snapshot: OrgSnapshot | undefined
): { ids: Set<string>; names: string[] } {
	const ids = new Set<string>();
	const names: string[] = [];
	if (!snapshot) return { ids, names };
	const member = snapshot.members.find((m) => m.id === memberId);
	const teamsById = new Map(snapshot.teams.map((t) => [t.id, t]));
	const addTeam = (teamId: string | undefined) => {
		if (!teamId || ids.has(teamId)) return;
		const team = teamsById.get(teamId);
		if (!team) return;
		ids.add(team.id);
		names.push(team.name);
	};
	addTeam(member?.home_team_id);
	for (const team of snapshot.teams) {
		if (team.lead_member_id === memberId) addTeam(team.id);
	}
	return { ids, names };
}

/** Collects non-archived projects allocated to the member's teams or areas they lead. */
function resolveAllocatedProjects(
	memberId: string,
	teamIds: ReadonlySet<string>,
	snapshot: OrgSnapshot | undefined
): string[] {
	if (!snapshot?.projects?.length) return [];
	const projectIds = new Set<string>();
	for (const pt of snapshot.project_teams ?? []) {
		if (teamIds.has(pt.team_id)) projectIds.add(pt.project_id);
	}
	for (const area of snapshot.areas ?? []) {
		if (!area.deleted && area.lead_member_id === memberId) projectIds.add(area.project_id);
	}
	const names: string[] = [];
	for (const project of snapshot.projects) {
		if (project.archived) continue;
		if (projectIds.has(project.id)) names.push(project.name);
	}
	return names;
}

/**
 * Builds the public hover card model for an external member.
 * Fail-closed: returns `undefined` when no validated `externalSession` is present.
 * Never exposes raw hostnames or workspace paths.
 */
export function buildRemoteMemberCardData({
	memberId,
	snapshot,
	externalSession,
	presence,
	focusTaskKey,
	now = Date.now()
}: {
	memberId: string;
	snapshot?: OrgSnapshot;
	externalSession?: ExternalSessionSummary;
	presence?: PresenceId;
	focusTaskKey?: string;
	now?: number;
}): RemoteMemberCardData | undefined {
	if (!externalSession) return undefined;
	const { ids: teamIds, names: teamNames } = resolveMemberTeams(memberId, snapshot);
	const projectNames = resolveAllocatedProjects(memberId, teamIds, snapshot);
	const knownPresence = presence && presence !== 'unknown' ? presence : undefined;
	const presenceLabel = knownPresence ? PRESENCE_WORD[knownPresence] : 'Connected';
	const presenceTone: PresenceTone = knownPresence ? PRESENCE_TONE[knownPresence] : 'ok';
	const harness = externalSession.harness?.trim();
	const focus = focusTaskKey?.trim();

	return {
		memberId,
		presenceLabel,
		presenceTone,
		teamNames,
		projectNames,
		...(focus ? { focusTaskKey: focus } : {}),
		modeText: harness ? `External · ${harness}` : 'External',
		officeText: `Connected to ${externalSession.connected_office_name}`,
		leaseText: formatLeaseDetail(
			externalSession.lease_state,
			externalSession.lease_expires_at,
			now
		),
		leaseTone: leaseStateTone(externalSession.lease_state)
	};
}

/** Computes viewport-clamped fixed coordinates for the hover card (flips above anchor when bottom overflows). */
export function computeTooltipPosition(
	anchor: Pick<ViewportRect, 'left' | 'top' | 'bottom'>,
	tip: { width: number; height: number },
	viewport: { width: number; height: number }
): TooltipPlacement {
	let left = anchor.left;
	if (left + tip.width > viewport.width - PAD) {
		left = viewport.width - tip.width - PAD;
	}
	left = Math.max(PAD, left);

	let top = anchor.bottom + GAP;
	if (top + tip.height > viewport.height - PAD && anchor.top - tip.height - GAP >= PAD) {
		top = anchor.top - tip.height - GAP;
	}
	top = Math.min(Math.max(PAD, top), Math.max(PAD, viewport.height - tip.height - PAD));

	return { left: Math.round(left), top: Math.round(top) };
}
