// The Organization overview (prototype v6 pages/organization.js): who owns it, where HQ runs, the
// four count tiles and the teams list, all derived from the shell's snapshot and offices.
import type { OfficeInfo, OrgSnapshot } from '$lib/proto';
import {
	byName,
	leadOf,
	membersOfTeam,
	organizationCounts,
	owner,
	withoutFormer
} from '../../model';

export interface OverviewTeam {
	id: string;
	name: string;
	lead?: string;
	members: number;
}

export interface OrganizationOverview {
	owner?: string;
	headquarters?: { name: string; host: string };
	teams: OverviewTeam[];
	members: { total: number; people: number; agents: number };
	activeProjects: number;
	offices: { total: number; online: number; offline: number };
}

export function organizationOverview(
	snapshot: OrgSnapshot,
	offices: readonly OfficeInfo[]
): OrganizationOverview {
	const s = withoutFormer(snapshot);
	const counts = organizationCounts(s);
	const hq = offices.find((o) => o.role === 'hq');
	// Same rule as Home: an office the host hasn't reported on yet counts as online.
	const online = offices.filter((o) => o.status === 'active' || o.status === undefined).length;
	return {
		owner: owner(s)?.name,
		headquarters: hq && { name: hq.name, host: hq.host },
		teams: [...s.teams].sort(byName).map((team) => ({
			id: team.id,
			name: team.name,
			lead: leadOf(s, team)?.name,
			members: membersOfTeam(s, team.id).length
		})),
		members: {
			total: counts.people + counts.agents + counts.others,
			people: counts.people,
			agents: counts.agents
		},
		activeProjects: (s.projects ?? []).filter((p) => !p.archived).length,
		offices: { total: offices.length, online, offline: offices.length - online }
	};
}
