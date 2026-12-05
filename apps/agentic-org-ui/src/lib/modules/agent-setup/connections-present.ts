import type { WireConnection } from './http-wire';
import type { BindingStatus, WireBinding } from './setup-readers';

export interface OfficeConnectionStatus {
	officeId: string;
	/** Server-reported readiness; absent when the server sent no state for this office. */
	status?: BindingStatus;
	stale?: boolean;
	modelCount: number;
}

/** What a provider connection row and detail dialog show; only fields the server sends. */
export interface ConnectionDisplay {
	id: string;
	revision: number;
	/** Read-only connection slug (`key` on the wire); never labeled bare "Key". */
	slug: string;
	provider: string;
	providerType: string;
	authMode: string;
	subscriptionIdentity?: string;
	displayName: string;
	endpointUrl?: string;
	enabled: boolean;
	archived: boolean;
	maxConcurrentTurns: number;
	offices: OfficeConnectionStatus[];
	/** Distinct models discovered across all of this connection's office bindings. */
	discoveredModelCount: number;
}

export function presentConnection(
	connection: WireConnection,
	bindings: readonly WireBinding[]
): ConnectionDisplay {
	const mine = bindings.filter((b) => b.connectionId === connection.id);
	const discovered = new Set(mine.flatMap((b) => b.modelIds));
	return {
		id: connection.id,
		revision: connection.revision,
		slug: connection.key,
		provider: connection.runtimeDriver,
		providerType: connection.providerType,
		authMode: connection.authMode,
		...(connection.subscriptionIdentity
			? { subscriptionIdentity: connection.subscriptionIdentity }
			: {}),
		displayName: connection.name,
		...(connection.endpointUrl ? { endpointUrl: connection.endpointUrl } : {}),
		enabled: connection.enabled,
		archived: connection.archived,
		maxConcurrentTurns: connection.maxConcurrentTurns,
		offices: mine.map((b) => ({
			officeId: b.officeId,
			...(b.status ? { status: b.status } : {}),
			...(b.stale !== undefined ? { stale: b.stale } : {}),
			modelCount: new Set(b.modelIds).size
		})),
		discoveredModelCount: discovered.size
	};
}
