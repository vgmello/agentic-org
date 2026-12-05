import { describe, expect, it } from 'vitest';
import type { Member, OfficeInfo, OrgSnapshot } from '$lib/proto';
import { organizationOverview } from './overview-model';

const member = (id: string, kind: Member['kind'], extra: Partial<Member> = {}): Member => ({
	id,
	kind,
	name: id.toUpperCase(),
	version: 1,
	...extra
});

const snapshot: OrgSnapshot = {
	position: { epoch: 1, seq: 1 },
	teams: [
		{ id: 'web', name: 'Web', slug: 'web', version: 1 },
		{ id: 'eng', name: 'Engineering', slug: 'engineering', lead_member_id: 'ada', version: 1 },
		// A lead outside the team is not shown as its lead.
		{ id: 'ops', name: 'Ops', slug: 'ops', lead_member_id: 'bob', version: 1 }
	],
	members: [
		member('own', 'person', { owner: true, home_team_id: 'eng' }),
		member('ada', 'person', { home_team_id: 'eng' }),
		member('bob', 'agent', { home_team_id: 'eng' }),
		member('cy', 'agent', { home_team_id: 'web' }),
		member('gone', 'agent', {
			home_team_id: 'web',
			agent: {
				role: 'r',
				title: 't',
				runtime: 'codex',
				messaging_name: 'gone',
				status: 'offboarded'
			}
		})
	],
	projects: [
		{ id: 'p1', name: 'One' },
		{ id: 'p2', name: 'Two', archived: true }
	]
};

const office = (id: string, extra: Partial<OfficeInfo>): OfficeInfo => ({
	id,
	organization_id: 'o',
	name: id,
	host: `${id}-host`,
	...extra
});

describe('organizationOverview', () => {
	it('counts real data: owner and former agents left out, archived projects excluded', () => {
		const o = organizationOverview(snapshot, [
			office('sat', { role: 'satellite', status: 'offline' }),
			office('main', { role: 'hq', status: 'active' }),
			office('new', { role: 'satellite' })
		]);
		expect(o.owner).toBe('OWN');
		expect(o.headquarters).toEqual({ name: 'main', host: 'main-host' });
		expect(o.members).toEqual({ total: 3, people: 1, agents: 2 });
		expect(o.activeProjects).toBe(1);
		expect(o.offices).toEqual({ total: 3, online: 2, offline: 1 });
		expect(o.teams).toEqual([
			{ id: 'eng', name: 'Engineering', lead: 'ADA', members: 2 },
			{ id: 'ops', name: 'Ops', lead: undefined, members: 0 },
			{ id: 'web', name: 'Web', lead: undefined, members: 1 }
		]);
	});

	it('has no headquarters or owner when none is known', () => {
		const o = organizationOverview({ ...snapshot, members: [], teams: [] }, []);
		expect(o.owner).toBeUndefined();
		expect(o.headquarters).toBeUndefined();
		expect(o.teams).toEqual([]);
		expect(o.offices).toEqual({ total: 0, online: 0, offline: 0 });
	});
});
