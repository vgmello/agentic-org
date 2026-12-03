import { asArr, asBool, asRec, asStr } from '$lib/platform/http/decode';
import { unwrapGatewayResult, type GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import {
	decodeConnections,
	decodeProfiles,
	type WireConnection,
	type WireProfile
} from './http-wire';

/** The four values Rust `ConnectionReadinessStatus` sends. */
export type BindingStatus = 'unknown' | 'ready' | 'auth_expired' | 'unavailable';

const BINDING_STATUSES: readonly string[] = ['unknown', 'ready', 'auth_expired', 'unavailable'];

function asBindingStatus(raw: string | undefined): BindingStatus | undefined {
	return raw !== undefined && BINDING_STATUSES.includes(raw) ? (raw as BindingStatus) : undefined;
}

/** One office's binding of a provider connection, as the server reports it. */
export interface WireBinding {
	officeId: string;
	connectionId: string;
	/** Absent when the server sent no state or a value outside the four known ones. */
	status?: BindingStatus;
	stale?: boolean;
	/** Usable model ids: `entitlement` is not `denied` and the model is not `stale`. */
	modelIds: string[];
}

/** Decodes `provider-connections/bindings`; rows without an office or connection id are dropped. */
function decodeBindings(raw: unknown): WireBinding[] {
	const rec = asRec(raw);
	const out: WireBinding[] = [];
	for (const item of asArr(rec?.bindings)) {
		const r = asRec(item);
		const binding = asRec(r?.binding);
		const officeId = asStr(binding?.office_id);
		const connectionId = asStr(binding?.connection_id);
		if (!r || !officeId || !connectionId) continue;
		const state = asRec(r.state);
		const status = asBindingStatus(asStr(state?.status));
		const stale = asBool(state?.stale);
		const modelIds = asArr(r.models)
			.map((m) => asRec(m))
			.filter((m) => m && asStr(m.entitlement) !== 'denied' && asBool(m.stale) !== true)
			.map((m) => asStr(m?.model_id))
			.filter((id): id is string => id !== undefined);
		out.push({
			officeId,
			connectionId,
			...(status ? { status } : {}),
			...(stale !== undefined ? { stale } : {}),
			modelIds
		});
	}
	return out;
}

export interface SetupReaders {
	readConnections(organizationId: string, signal?: AbortSignal): Promise<WireConnection[]>;
	readProfiles(organizationId: string, signal?: AbortSignal): Promise<WireProfile[]>;
	readBindings(organizationId: string, signal?: AbortSignal): Promise<WireBinding[]>;
}

/**
 * Org-scoped agent-setup list readers. A failed call rejects with the structured API error (`AppError` with its
 * `code`), so `[]` means only "the server said there are none". An aborted call rejects too; callers that abort
 * ignore it.
 */
export function createSetupReaders(http: Pick<GatewayHttpTransport, 'read'>): SetupReaders {
	const base = (organizationId: string) =>
		`/api/v1/organizations/${encodeURIComponent(organizationId)}`;

	return {
		async readConnections(organizationId, signal) {
			const reply = await http.read(`${base(organizationId)}/provider-connections`, signal);
			return decodeConnections(unwrapGatewayResult(reply, 'Provider connections failed.'));
		},
		async readProfiles(organizationId, signal) {
			const reply = await http.read(`${base(organizationId)}/model-profiles`, signal);
			return decodeProfiles(unwrapGatewayResult(reply, 'Model profiles failed.'));
		},
		async readBindings(organizationId, signal) {
			const reply = await http.read(
				`${base(organizationId)}/provider-connections/bindings`,
				signal
			);
			return decodeBindings(unwrapGatewayResult(reply, 'Provider bindings failed.'));
		}
	};
}
