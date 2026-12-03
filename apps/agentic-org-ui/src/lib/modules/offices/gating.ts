import type { OfficesApi } from './api';

type Supports = Pick<OfficesApi, 'supports'>;

/**
 * Who is offered Invite another machine and Remove office: HQ's owner only, known from the organization snapshot (`viewerAccess`, not from the offices read) (`require_hq_owner` in org-office
 * `invitations/invite.rs` and `removal.rs`), and only where this build can perform the call.
 */
export function officeAdminRights(
	owner: boolean,
	api: Supports
): { canInvite: boolean; canRemove: boolean } {
	return {
		canInvite: owner && (api.supports?.('invite') ?? true),
		canRemove: owner && (api.supports?.('removeOffice') ?? true)
	};
}
