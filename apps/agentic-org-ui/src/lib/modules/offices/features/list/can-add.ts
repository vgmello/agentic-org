import type { OfficesApi } from '../../api';

/** "Add office › On this instance": the instance's administrator, and only when the gateway has the route. */
export function canAddOnInstanceFor(
	isAdministrator: boolean,
	api: Pick<OfficesApi, 'supports'>
): boolean {
	return isAdministrator && (api.supports?.('addOnInstance') ?? true);
}
