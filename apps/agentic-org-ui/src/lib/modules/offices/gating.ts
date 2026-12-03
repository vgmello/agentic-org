import type { OfficesApi } from './api';
import type { OfficesOverview } from './types';

type Supports = Pick<OfficesApi, 'supports'>;

/**
 * Who is offered Invite another machine and Remove office: HQ's owner only (`require_hq_owner` in org-office
 * `invitations/invite.rs` and `removal.rs`), and only where this build can perform the call.
 */
export function officeAdminRights(
	overview: Pick<OfficesOverview, 'viewer'> | undefined,
	api: Supports
): { canInvite: boolean; canRemove: boolean } {
	const owner = overview?.viewer.isOwner ?? false;
	return {
		canInvite: owner && (api.supports?.('invite') ?? true),
		canRemove: owner && (api.supports?.('removeOffice') ?? true)
	};
}
