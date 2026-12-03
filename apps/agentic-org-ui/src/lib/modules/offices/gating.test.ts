import { describe, expect, it } from 'vitest';
import { officeAdminRights } from './gating';

const viewer = (isOwner: boolean) => ({ viewer: { isAdministrator: true, isOwner } });

describe('officeAdminRights', () => {
	it('offers invite and remove to the owner where the API can do them', () => {
		expect(officeAdminRights(viewer(true), {})).toEqual({ canInvite: true, canRemove: true });
	});

	it('offers neither to anyone but the owner, even an administrator', () => {
		expect(officeAdminRights(viewer(false), {})).toEqual({ canInvite: false, canRemove: false });
		expect(officeAdminRights(undefined, {})).toEqual({ canInvite: false, canRemove: false });
	});

	it('hides what the API cannot perform', () => {
		const supports = (m: string) => m === 'removeOffice';
		expect(officeAdminRights(viewer(true), { supports })).toEqual({
			canInvite: false,
			canRemove: true
		});
	});
});
