import type { OrgFeedNotice, Position } from '$lib/proto';
import { asNum, asRec, asStr } from '$lib/platform/http/decode';
import { organizationFeedCursor, organizationFeedPosition } from '$lib/platform/http/event-cursor';
import type { EventStreamHandlers, Subscription } from '$lib/platform/http/events';

export interface OrgFeedSession {
	readonly instance_id: string;
	readonly organizations: readonly { readonly org_id: string }[];
}

export interface GatewayOrgFeedDeps {
	getSession: () => OrgFeedSession | undefined;
	subscribeEvents: (
		subscriptions: readonly Subscription[],
		handlers: EventStreamHandlers
	) => () => void;
	onStateChanged?: (
		listener: (state: { kind: string; reauth?: unknown; session?: OrgFeedSession }) => void
	) => () => void;
	onSessionEnded?: (listener: () => void) => () => void;
	shownPosition: (organizationId: string) => Position | undefined;
}

function orgScopeId(scope: unknown): string | undefined {
	const rec = asRec(scope);
	return rec?.kind === 'organization' ? asStr(rec.org_id) : undefined;
}

function readPositionFromData(data: unknown): Position | undefined {
	const pos = asRec(asRec(data)?.position);
	const epoch = asNum(pos?.epoch);
	const seq = asNum(pos?.seq);
	if (
		epoch !== undefined &&
		seq !== undefined &&
		Number.isSafeInteger(epoch) &&
		Number.isSafeInteger(seq) &&
		epoch >= 0 &&
		seq >= 0
	) {
		return { epoch, seq };
	}
	return undefined;
}

/**
 * Wires the organization structure feed (`feed: 'organization'`) over the shared multiplexed SSE
 * stream (`TASK-403`). Emits `changed` notices only for `org.changed` events (never `inbox.changed`),
 * emits `resync` when the gateway signals `snapshot_required`/`slow_consumer` (e.g. non-owner human
 * or cursor gap), tracks per-organization live/paused state, and reconnects across session rotation.
 */
export function createGatewayOrgFeed(deps: GatewayOrgFeedDeps) {
	const listeners = new Set<(notice: OrgFeedNotice) => void>();
	const extraOrgIds = new Set<string>();
	const liveByOrg = new Map<string, boolean>();
	let stopStream: (() => void) | undefined;
	let subscribedKey = '';
	let activeSession: OrgFeedSession | undefined;

	const emit = (notice: OrgFeedNotice) => {
		for (const listener of [...listeners]) {
			try {
				listener(notice);
			} catch {
				/* Isolate listener failures so one subscriber cannot break the feed. */
			}
		}
	};

	const targetOrgIds = (session: OrgFeedSession): string[] => {
		const ids = new Set<string>();
		for (const org of session.organizations) ids.add(org.org_id);
		for (const id of extraOrgIds) ids.add(id);
		return [...ids].sort();
	};

	const closeStream = () => {
		stopStream?.();
		stopStream = undefined;
		subscribedKey = '';
	};

	const syncSubscription = (force = false) => {
		if (!listeners.size) {
			closeStream();
			return;
		}
		const session = deps.getSession();
		if (!session) {
			closeStream();
			return;
		}
		const orgIds = targetOrgIds(session);
		if (!orgIds.length) {
			closeStream();
			return;
		}
		const nextKey = `${session.instance_id}:${orgIds.join(',')}`;
		if (!force && stopStream && activeSession === session && subscribedKey === nextKey) return;

		closeStream();
		activeSession = session;
		subscribedKey = nextKey;

		const subscriptions: Subscription[] = orgIds.map((orgId) => {
			const pos = deps.shownPosition(orgId);
			return {
				scope: { kind: 'organization', instance_id: session.instance_id, org_id: orgId },
				feed: 'organization',
				...(pos ? { cursor: organizationFeedCursor(orgId, pos) } : {})
			};
		});

		stopStream = deps.subscribeEvents(subscriptions, {
			onReady: (frame) => {
				for (const sub of frame.subscriptions) {
					if (sub.feed !== 'organization') continue;
					const orgId = orgScopeId(sub.scope);
					if (!orgId) continue;
					liveByOrg.set(orgId, true);
					emit({ kind: 'live', organization_id: orgId, live: true });
				}
			},
			onUnavailable: (frame) => {
				if (frame.feed !== 'organization') return;
				const orgId = orgScopeId(frame.scope);
				if (!orgId) return;
				liveByOrg.set(orgId, false);
				emit({ kind: 'live', organization_id: orgId, live: false });
			},
			onChange: (frame) => {
				if (frame.feed !== 'organization' || frame.event !== 'org.changed') return;
				const orgId = orgScopeId(frame.scope);
				if (!orgId) return;
				const position =
					organizationFeedPosition(orgId, frame.cursor) ?? readPositionFromData(frame.data);
				if (position) {
					emit({ kind: 'changed', organization_id: orgId, position });
				} else {
					emit({ kind: 'resync', organization_id: orgId });
				}
			},
			onResync: (frame) => {
				if (frame.feed !== 'organization') return;
				const orgId = orgScopeId(frame.scope);
				if (!orgId) return;
				emit({ kind: 'resync', organization_id: orgId });
			}
		});
	};

	deps.onStateChanged?.((state) => {
		if (state.kind === 'signed-out') {
			activeSession = undefined;
			extraOrgIds.clear();
			liveByOrg.clear();
			closeStream();
			return;
		}
		if (
			state.kind === 'signed-in' &&
			!state.reauth &&
			state.session &&
			state.session !== activeSession
		) {
			syncSubscription(true);
		}
	});

	deps.onSessionEnded?.(() => {
		activeSession = undefined;
		extraOrgIds.clear();
		liveByOrg.clear();
		closeStream();
	});

	return Object.freeze({
		onFeed(listener: (notice: OrgFeedNotice) => void): () => void {
			listeners.add(listener);
			syncSubscription();
			return () => {
				listeners.delete(listener);
				if (!listeners.size) closeStream();
			};
		},
		retryFeed(organizationId: string): void {
			if (!deps.getSession()) return;
			extraOrgIds.add(organizationId);
			syncSubscription(true);
		},
		feedLive(organizationId: string): boolean | undefined {
			if (!deps.getSession()) return undefined;
			const added = !extraOrgIds.has(organizationId);
			extraOrgIds.add(organizationId);
			if (added && listeners.size) syncSubscription();
			return liveByOrg.get(organizationId);
		}
	});
}
