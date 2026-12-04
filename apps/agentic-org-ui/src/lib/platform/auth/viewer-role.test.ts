import { describe, expect, it } from 'vitest';
import type { OrgSnapshot } from '$lib/proto';
import type { AppSessionState } from './app-session.svelte';
import {
	accountMenuText,
	canAddPerson,
	canHire,
	canManageAgent,
	canReadSessionLog,
	viewerAccess
} from './viewer-role';

// owner-1 owns; lead-1 leads Platform, which sits under Eng (led by lead-2); member-1 leads nothing.
const snapshot = {
	members: [{ id: 'owner-1', owner: true }, { id: 'lead-1' }, { id: 'lead-2' }, { id: 'member-1' }],
	teams: [
		{ id: 'eng', lead_member_id: 'lead-2' },
		{ id: 'platform', owner_team_id: 'eng', lead_member_id: 'lead-1' },
		{ id: 'design' }
	]
} as unknown as OrgSnapshot;

const signedIn = (employeeId: string, admin = false): AppSessionState =>
	({
		kind: 'signed-in',
		session: {
			admin,
			organizations: [{ org_id: 'org-1', employee_id: employeeId, office_ids: [] }]
		}
	}) as unknown as AppSessionState;

describe('canAddPerson', () => {
	it('is the owner only: no administrator or team-lead exception', () => {
		expect(canAddPerson(snapshot, 'owner-1')).toBe(true);
		expect(canAddPerson(snapshot, 'lead-1')).toBe(false);
		expect(canAddPerson(snapshot, 'member-1')).toBe(false);
		expect(canAddPerson(snapshot, undefined)).toBe(false);
		expect(canAddPerson(null, 'owner-1')).toBe(false);
		expect(viewerAccess(signedIn('member-1', true), 'org-1', snapshot).canAddPerson).toBe(false);
	});
});

describe('canHire', () => {
	it('lets the owner hire anywhere and a team lead into the team or below it', () => {
		expect(canHire(snapshot, 'owner-1')).toBe(true);
		expect(canHire(snapshot, 'owner-1', 'design')).toBe(true);
		expect(canHire(snapshot, 'lead-1')).toBe(true);
		expect(canHire(snapshot, 'lead-1', 'platform')).toBe(true);
		expect(canHire(snapshot, 'lead-2', 'platform')).toBe(true);
		expect(canHire(snapshot, 'lead-1', 'eng')).toBe(false);
		expect(canHire(snapshot, 'lead-1', 'design')).toBe(false);
	});

	it('refuses an administrator who is not the owner and a plain member', () => {
		expect(viewerAccess(signedIn('member-1', true), 'org-1', snapshot).canHire()).toBe(false);
		expect(canHire(snapshot, 'member-1')).toBe(false);
		expect(canHire(snapshot, undefined)).toBe(false);
	});
});

describe('viewerAccess', () => {
	it('only permits a real signed-in owner or administrator to read logs', () => {
		expect(canReadSessionLog(signedIn('owner-1'), 'org-1', snapshot)).toBe(true);
		expect(canReadSessionLog(signedIn('member-1', true), 'org-1', snapshot)).toBe(true);
		expect(canReadSessionLog(signedIn('member-1'), 'org-1', snapshot)).toBe(false);
		expect(canReadSessionLog(signedIn('lead-1'), 'org-1', snapshot)).toBe(false);
		expect(canReadSessionLog({ kind: 'loading' }, 'org-1', snapshot)).toBe(false);
		expect(
			canReadSessionLog(
				{ ...signedIn('owner-1'), authless: true } as AppSessionState,
				'org-1',
				snapshot
			)
		).toBe(false);
	});
	it('says Owner only for the owner, and reads the caller from the session link', () => {
		expect(viewerAccess(signedIn('owner-1'), 'org-1', snapshot).label).toBe('Owner');
		expect(viewerAccess(signedIn('lead-1'), 'org-1', snapshot).label).toBe('Member');
		expect(viewerAccess(signedIn('lead-1'), 'org-1', snapshot).canHire('platform')).toBe(true);
		expect(viewerAccess(signedIn('member-1', true), 'org-1', snapshot).label).toBe('Administrator');
		expect(viewerAccess(signedIn('owner-1'), 'other-org', snapshot).label).toBe('Member');
		expect(viewerAccess({ kind: 'loading' }, 'org-1', snapshot).canHire()).toBe(false);
	});

	it('treats local authless as the owner', () => {
		const authless = {
			kind: 'signed-in',
			authless: true,
			session: {}
		} as unknown as AppSessionState;
		expect(viewerAccess(authless, 'org-1', snapshot).owner).toBe(true);
		expect(viewerAccess(authless, 'org-1', null).owner).toBe(false);
	});
});

describe('account menu role label', () => {
	it('is unknown (no role word) until the snapshot loads, then the right role', () => {
		const owner = signedIn('owner-1');
		expect(viewerAccess(owner, 'org-1', null).label).toBeUndefined();
		expect(accountMenuText(viewerAccess(owner, 'org-1', null).label)).toBe('You');
		expect(accountMenuText(viewerAccess(owner, 'org-1', snapshot).label)).toBe('You · Owner');
		expect(viewerAccess(signedIn('member-1', true), 'org-1', null).label).toBeUndefined();
		expect(viewerAccess(signedIn('member-1', true), 'org-1', snapshot).label).toBe('Administrator');
		expect(viewerAccess(signedIn('member-1'), 'org-1', snapshot).label).toBe('Member');
	});
});

describe('canManageAgent', () => {
	// Agents: a1 in Platform (lead-1's team, under Eng), a2 in Design, hr is built in.
	const agents = {
		members: [
			...snapshot.members.map((m) => ({ ...m, kind: 'person' })),
			{ id: 'a1', kind: 'agent', home_team_id: 'platform' },
			{ id: 'a2', kind: 'agent', home_team_id: 'design' },
			{ id: 'hr', kind: 'agent', home_team_id: 'design', builtin_key: 'hr' }
		],
		teams: snapshot.teams
	} as unknown as OrgSnapshot;
	const agent = (id: string) => agents.members.find((m) => m.id === id)!;

	it("is the office's rule: the owner, or a person leading the agent's team or one above it", () => {
		expect(canManageAgent(agents, 'owner-1', agent('a1'))).toBe(true);
		expect(canManageAgent(agents, 'owner-1', agent('a2'))).toBe(true);
		expect(canManageAgent(agents, 'lead-1', agent('a1'))).toBe(true);
		expect(canManageAgent(agents, 'lead-2', agent('a1'))).toBe(true);
		expect(canManageAgent(agents, 'lead-1', agent('a2'))).toBe(false);
	});

	it('refuses a plain member, an unknown viewer and a person target', () => {
		expect(canManageAgent(agents, 'member-1', agent('a1'))).toBe(false);
		expect(canManageAgent(agents, undefined, agent('a1'))).toBe(false);
		expect(canManageAgent(null, 'owner-1', agent('a1'))).toBe(false);
		expect(canManageAgent(agents, 'owner-1', agent('lead-1'))).toBe(false);
	});

	it('leaves a built-in agent to the owner, and an agent leading its own team to the team above', () => {
		expect(canManageAgent(agents, 'owner-1', agent('hr'))).toBe(true);
		expect(canManageAgent(agents, 'lead-1', agent('hr'))).toBe(false);
		const led = {
			...agents,
			teams: [
				{ id: 'eng', lead_member_id: 'lead-2' },
				{ id: 'platform', owner_team_id: 'eng', lead_member_id: 'a1' }
			]
		} as unknown as OrgSnapshot;
		expect(canManageAgent(led, 'lead-1', agent('a1'))).toBe(false);
		expect(canManageAgent(led, 'lead-2', agent('a1'))).toBe(true);
	});
});
