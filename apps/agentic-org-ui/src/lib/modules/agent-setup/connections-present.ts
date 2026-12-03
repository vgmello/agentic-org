import type { WireConnection } from './http-wire';
import type { BindingStatus, WireBinding } from './setup-readers';

export interface OfficeConnectionStatus {
	officeId: string;
	/** Server-reported readiness; absent when the server sent no state for this office. */
	status?: BindingStatus;
	stale?: boolean;
	modelCount: number;
}

/** What a provider connection row shows; only fields the server sends. */
export interface ConnectionDisplay {
	id: string;
	provider: string;
	displayName: string;
	enabled: boolean;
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
		provider: connection.runtimeDriver,
		displayName: connection.name,
		enabled: connection.enabled,
		offices: mine.map((b) => ({
			officeId: b.officeId,
			...(b.status ? { status: b.status } : {}),
			...(b.stale !== undefined ? { stale: b.stale } : {}),
			modelCount: new Set(b.modelIds).size
		})),
		discoveredModelCount: discovered.size
	};
}
