import type { AppError } from '$lib/proto';
import {
	readGatewayAppError,
	gatewayStatusCode,
	type GatewayHttpTransport,
	type GatewayReply
} from '$lib/platform/http/gateway-errors';
import { asRec, asStr } from '$lib/platform/http/decode';

const FALLBACK = 'The office could not be removed.';

/**
 * `POST /api/v1/organizations/{org}/offices/{office}/remove` (`apps/agentic-org-web/src/api/office_routes.rs`,
 * `OfficeRemove`). HQ's owner only (`require_hq_owner`, org-office `invitations/removal.rs`). The route accepts an
 * empty or `{}` body and nothing else, so it has no field for an idempotency key; a retry after an unconfirmed reply
 * is answered `not_found` or `conflict` by the server once the first call took effect. The result is
 * `OfficeRemoveResult { office_id, revoked_serials }`.
 */
export function createHttpOfficeRemoveApi({
	http
}: {
	http: Pick<GatewayHttpTransport, 'submit'>;
}): { removeOffice(organizationId: string, officeId: string): Promise<void> } {
	return Object.freeze({
		async removeOffice(organizationId: string, officeId: string): Promise<void> {
			const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/offices/${encodeURIComponent(officeId)}/remove`;
			let reply: GatewayReply;
			try {
				reply = await http.submit(path, {});
			} catch {
				throw {
					source: 'api',
					code: 'unavailable',
					message: 'The removal could not be confirmed. Check the office list before trying again.'
				} satisfies AppError;
			}
			if (reply.status !== 200) {
				throw readGatewayAppError(reply.body, gatewayStatusCode(reply.status), FALLBACK);
			}
			const result = asRec(asRec(reply.body)?.result);
			if (asStr(result?.office_id) !== officeId) {
				throw {
					source: 'api',
					code: 'unavailable',
					message: 'The removal could not be confirmed. Check the office list before trying again.'
				} satisfies AppError;
			}
		}
	});
}
