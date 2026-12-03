import { asArr, asBool, asRec, asStr } from '$lib/platform/http/decode';
import { unwrapGatewayResult, type GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import {
	decodeConnections,
	decodeProfiles,
	type WireConnection,
	type WireProfile
} from './http-wire';

/** One office's binding of a provider connection, as the server reports it. */
export interface WireBinding {
	officeId: string;
	connectionId: string;
	/** `unknown | ready | auth_expired | unavailable`; absent when the server sent no state. */
	status?: string;
	stale?: boolean;
	/** Model ids the office discovered through this binding. */
	modelIds: string[];
}

/** Decodes `provider-connections/bindings`; rows without an office or connection id are dropped. */
export function decodeBindings(raw: unknown): WireBinding[] {
	const rec = asRec(raw);
	const out: WireBinding[] = [];
	for (const item of asArr(rec?.bindings)) {
		const r = asRec(item);
		const binding = asRec(r?.binding);
		const officeId = asStr(binding?.office_id);
		const connectionId = asStr(binding?.connection_id);
		if (!r || !officeId || !connectionId) continue;
		const state = asRec(r.state);
		const status = asStr(state?.status);
		const stale = asBool(state?.stale);
		const modelIds = asArr(r.models)
			.map((m) => asStr(asRec(m)?.model_id))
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

/** Org-scoped agent-setup list readers. Each answers `[]` when the call fails or is aborted. */
export function createSetupReaders(http: Pick<GatewayHttpTransport, 'read'>): SetupReaders {
	const base = (organizationId: string) =>
		`/api/v1/organizations/${encodeURIComponent(organizationId)}`;

	return {
		async readConnections(organizationId, signal) {
			try {
				const reply = await http.read(`${base(organizationId)}/provider-connections`, signal);
				if (reply.status !== 200) return [];
				return decodeConnections(unwrapGatewayResult(reply, 'Provider connections failed.'));
			} catch {
				return [];
			}
		},
		async readProfiles(organizationId, signal) {
			try {
				const reply = await http.read(`${base(organizationId)}/model-profiles`, signal);
				if (reply.status !== 200) return [];
				return decodeProfiles(unwrapGatewayResult(reply, 'Model profiles failed.'));
			} catch {
				return [];
			}
		},
		async readBindings(organizationId, signal) {
			try {
				const reply = await http.read(
					`${base(organizationId)}/provider-connections/bindings`,
					signal
				);
				if (reply.status !== 200) return [];
				return decodeBindings(unwrapGatewayResult(reply, 'Provider bindings failed.'));
			} catch {
				return [];
			}
		}
	};
}
