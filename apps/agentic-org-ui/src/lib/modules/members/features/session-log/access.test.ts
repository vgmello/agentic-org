import { expect, it } from 'vitest';
import type { AppSessionState } from '$lib/platform/auth/app-session.svelte';
import type { OrgSnapshot } from '$lib/proto';
import { canReadSessionLog } from './access';

const snapshot = {
	members: [{ id: 'owner', owner: true }, { id: 'member' }],
	teams: [{ id: 'team', lead_member_id: 'member' }]
} as unknown as OrgSnapshot;
const signedIn = (employeeId: string, admin = false, authless = false) =>
	({
		kind: 'signed-in',
		authless,
		session: { admin, organizations: [{ org_id: 'org', employee_id: employeeId }] }
	}) as AppSessionState;

it('permits the session-log surface for verified owners only', () => {
	expect(canReadSessionLog(signedIn('owner'), 'org', snapshot)).toBe(true);
	expect(canReadSessionLog(signedIn('member', true), 'org', snapshot)).toBe(false);
	expect(canReadSessionLog(signedIn('member'), 'org', snapshot)).toBe(false);
	expect(canReadSessionLog(signedIn('owner', false, true), 'org', snapshot)).toBe(true);
	expect(canReadSessionLog(signedIn('unlinked', true), 'org', snapshot)).toBe(false);
	expect(canReadSessionLog(signedIn('owner', true), 'org', undefined)).toBe(false);
	expect(canReadSessionLog(signedIn('owner', true), 'org', null)).toBe(false);
	expect(canReadSessionLog(signedIn('owner'), 'other', snapshot)).toBe(false);
	expect(canReadSessionLog({ kind: 'loading' }, 'org', snapshot)).toBe(false);
});
