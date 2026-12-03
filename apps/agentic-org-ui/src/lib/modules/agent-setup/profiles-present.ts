import type { WireConnection, WireProfile } from './http-wire';
import type { WireBinding } from './setup-readers';
import type { ProfileModel } from './types';

/** One entry of a profile's fallback chain. */
export interface ProfileConnectionDisplay {
	id: string;
	/** False when the profile names a connection the connection list does not contain. */
	known: boolean;
	displayName: string;
	provider: string;
	enabled: boolean;
	/** Some office reports this connection ready with non-stale state. */
	ready: boolean;
}

/** What a runtimes row shows; only fields the server sends. */
export interface ProfileDisplay {
	id: string;
	name: string;
	/** In the server's `connection_ids` order, which is the fallback order. Never sorted. */
	connections: ProfileConnectionDisplay[];
	readyCount: number;
	/** `null` until `model_profile.models` has answered for this profile. */
	models: ProfileModel[] | null;
}

function isReady(connection: WireConnection, bindings: readonly WireBinding[]): boolean {
	return (
		connection.enabled &&
		bindings.some(
			(b) => b.connectionId === connection.id && b.status === 'ready' && b.stale !== true
		)
	);
}

/**
 * Builds the runtimes display model. A connection id the profile names but the list lacks is kept
 * in place and flagged `known: false` (never counted ready), so the gap is visible, not hidden.
 */
export function presentProfiles(
	profiles: readonly WireProfile[],
	connections: readonly WireConnection[],
	bindings: readonly WireBinding[],
	modelsByProfile: Readonly<Record<string, ProfileModel[]>> = {}
): ProfileDisplay[] {
	const byId = new Map(connections.map((c) => [c.id, c]));
	return profiles.map((profile) => {
		const entries = profile.connectionIds.map((id): ProfileConnectionDisplay => {
			const c = byId.get(id);
			if (!c)
				return { id, known: false, displayName: id, provider: '', enabled: false, ready: false };
			return {
				id,
				known: true,
				displayName: c.name,
				provider: c.runtimeDriver,
				enabled: c.enabled,
				ready: isReady(c, bindings)
			};
		});
		return {
			id: profile.id,
			name: profile.name,
			connections: entries,
			readyCount: entries.filter((e) => e.ready).length,
			models: Object.hasOwn(modelsByProfile, profile.id) ? modelsByProfile[profile.id]! : null
		};
	});
}
