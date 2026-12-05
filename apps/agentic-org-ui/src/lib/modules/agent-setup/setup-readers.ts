import { asArr, asBool, asNonEmptyStr, asRec, asStr } from '$lib/platform/http/decode';
import { unwrapGatewayResult, type GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import {
	decodeConnections,
	decodeProfiles,
	type WireConnection,
	type WireProfile
} from './http-wire';
import type {
	CliRuntimesResult,
	DetectedCliRuntime,
	ListCliRuntimesOptions,
	ListConnectionsOptions
} from './types';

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

/** Decodes `GET /cli-runtimes`; malformed items and duplicate runtime IDs are dropped. */
export function decodeCliRuntimes(raw: unknown): CliRuntimesResult {
	const rec = asRec(raw);
	const officeId = asNonEmptyStr(rec?.office_id) ?? '';
	const seen = new Set<string>();
	const runtimes: DetectedCliRuntime[] = [];
	for (const item of asArr(rec?.runtimes)) {
		const r = asRec(item);
		const runtimeId = asNonEmptyStr(r?.runtime_id);
		const displayName = asNonEmptyStr(r?.display_name);
		const binaryName = asNonEmptyStr(r?.binary_name);
		const installed = asBool(r?.installed);
		if (!r || !runtimeId || !displayName || !binaryName || installed === undefined) continue;
		if (seen.has(runtimeId)) continue;
		seen.add(runtimeId);
		const protocol = asNonEmptyStr(r.protocol) ?? '';
		const providerType = asNonEmptyStr(r.provider_type) ?? '';
		const binaryPath = asNonEmptyStr(r.binary_path);
		runtimes.push({
			runtimeId,
			displayName,
			binaryName,
			protocol,
			providerType,
			installed,
			...(binaryPath ? { binaryPath } : {})
		});
	}
	return { officeId, runtimes };
}

function cliRuntimesPath(
	organizationId: string,
	options?: Pick<ListCliRuntimesOptions, 'officeId' | 'installed'>
): string {
	const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}/cli-runtimes`;
	const params: string[] = [];
	const officeId = options?.officeId?.trim();
	if (officeId) params.push(`office_id=${encodeURIComponent(officeId)}`);
	if (options?.installed !== undefined) {
		params.push(`installed=${options.installed ? 'true' : 'false'}`);
	}
	return params.length > 0 ? `${base}?${params.join('&')}` : base;
}

function connectionsPath(
	organizationId: string,
	options?: Pick<ListConnectionsOptions, 'includeArchived'>
): string {
	const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}/provider-connections`;
	return options?.includeArchived === true ? `${base}?include_archived=true` : base;
}

export interface SetupReaders {
	readConnections(
		organizationId: string,
		options?: ListConnectionsOptions
	): Promise<WireConnection[]>;
	readProfiles(organizationId: string, signal?: AbortSignal): Promise<WireProfile[]>;
	readBindings(organizationId: string, signal?: AbortSignal): Promise<WireBinding[]>;
	readCliRuntimes(
		organizationId: string,
		options?: ListCliRuntimesOptions
	): Promise<CliRuntimesResult>;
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
		async readConnections(organizationId, options) {
			const reply = await http.read(connectionsPath(organizationId, options), options?.signal);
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
		},
		async readCliRuntimes(organizationId, options) {
			const reply = await http.read(cliRuntimesPath(organizationId, options), options?.signal);
			return decodeCliRuntimes(unwrapGatewayResult(reply, 'CLI runtimes failed.'));
		}
	};
}
