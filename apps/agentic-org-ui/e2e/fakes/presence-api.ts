// Stands in for src/lib/platform/auth/presence-api.ts. Presence is seeded per page load from localStorage
// (`agentic-org.mock.presence`, member id -> wire word) and changed live with `emitPresence`.
import { decodePresence, decodePresenceCards } from '../../src/lib/platform/workspace/presence';
import {
	MemberPresenceStore,
	type PresenceApi,
	type PresenceFeedHandlers
} from '../../src/lib/platform/workspace/member-presence.svelte';

export const PRESENCE_KEY = 'agentic-org.mock.presence';
const feeds = new Set<PresenceFeedHandlers>();

function cards(): Record<string, string> {
	try {
		return JSON.parse(localStorage.getItem(PRESENCE_KEY) ?? '{}') as Record<string, string>;
	} catch {
		return {};
	}
}

/** One `member.presence_changed` event to every open feed. */
export function emitPresence(memberId: string, presence: string, taskKey?: string): void {
	for (const on of feeds) on.changed(memberId, decodePresence(presence), taskKey);
}

export const presenceApi: PresenceApi = {
	async list(_organizationId, signal) {
		signal.throwIfAborted();
		return decodePresenceCards(Object.entries(cards()).map(([id, presence]) => ({ id, presence })));
	},
	subscribe(_organizationId, on) {
		feeds.add(on);
		queueMicrotask(() => on.relist()); // the real feed's first `ready`
		return () => feeds.delete(on);
	},
	onSessionEnded: () => () => {}
};

export const memberPresence = new MemberPresenceStore(presenceApi);
