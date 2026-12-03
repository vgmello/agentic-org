import { describe, expect, it } from 'vitest';
import type { OrgSnapshot } from '$lib/proto';
import type { AppSessionState } from './app-session.svelte';
import { canManageMembers, roleLabel, viewerRole } from './viewer-role';

const snapshot = {
	members: [{ id: 'owner-1', owner: true }, { id: 'member-1' }]
} as unknown as OrgSnapshot;

const signedIn = (employeeId: string, admin = false): AppSessionState =>
	({
		kind: 'signed-in',
		session: {
			admin,
			organizations: [{ org_id: 'org-1', employee_id: employeeId, office_ids: [] }]
		}
	}) as unknown as AppSessionState;

describe('viewerRole', () => {
	it('names the owner only when the signed-in caller is the owner', () => {
		expect(viewerRole(signedIn('owner-1'), 'org-1', snapshot)).toBe('owner');
		expect(viewerRole(signedIn('member-1'), 'org-1', snapshot)).toBe('member');
	});

	it('names the instance administrator, and a plain member gets no management controls', () => {
		expect(viewerRole(signedIn('member-1', true), 'org-1', snapshot)).toBe('administrator');
		expect(canManageMembers('member')).toBe(false);
		expect(canManageMembers('owner')).toBe(true);
		expect(roleLabel('member')).toBe('Member');
	});

	it('treats an unknown caller or organization as a plain member and local authless as the owner', () => {
		expect(viewerRole(signedIn('member-1'), 'other-org', snapshot)).toBe('member');
		expect(viewerRole(signedIn('owner-1'), 'org-1', null)).toBe('member');
		expect(viewerRole({ kind: 'loading' }, 'org-1', snapshot)).toBe('member');
		expect(
			viewerRole(
				{ kind: 'signed-in', authless: true, session: {} } as unknown as AppSessionState,
				'org-1',
				null
			)
		).toBe('owner');
	});
});
