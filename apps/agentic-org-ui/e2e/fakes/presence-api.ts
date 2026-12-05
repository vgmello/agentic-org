// Stands in for src/lib/platform/auth/presence-api.ts. Presence is seeded per page load from localStorage
// (`agentic-org.mock.presence`, member id -> wire word) and changed live with `emitPresence`.
import {
	decodeExternalMemberSession,
	decodePresence,
	decodePresenceCards,
	type ExternalSessionSummary,
	type MemberSessionMode
} from '../../src/lib/platform/workspace/presence';
import { POC_ORG_ID } from './mock-mode';
import { POC_CURRENT_TASKS } from './poc-dataset';
import members from './data/members/members.json' with { type: 'json' };
import {
	MemberPresenceStore,
	type PresenceApi,
	type PresenceFeedHandlers
} from '../../src/lib/platform/workspace/member-presence.svelte';

export const PRESENCE_KEY = 'agentic-org.mock.presence';
export const EXTERNAL_KEY = 'agentic-org.mock.external-sessions';
const feeds = new Set<PresenceFeedHandlers>();

/** The fixture's `current_task_id` per member: set only where members.json records current work. */
function fixtureTasks(): Record<string, string> {
	const tasks: Record<string, string> = {};
	for (const [id, m] of Object.entries(
		members.members as Record<string, { workingOn?: { ref: string } }>
	))
		if (m.workingOn) tasks[id] = m.workingOn.ref;
	return tasks;
}

function cards(): Record<string, string> {
	try {
		return JSON.parse(localStorage.getItem(PRESENCE_KEY) ?? '{}') as Record<string, string>;
	} catch {
		return {};
	}
}

function mockExternals(): Record<
	string,
	{ session_mode?: MemberSessionMode; external_session?: ExternalSessionSummary }
> {
	try {
		return JSON.parse(localStorage.getItem(EXTERNAL_KEY) ?? '{}') as Record<
			string,
			{ session_mode?: MemberSessionMode; external_session?: ExternalSessionSummary }
		>;
	} catch {
		return {};
	}
}

/** One `member.presence_changed` event to every open feed. */
export function emitPresence(
	memberId: string,
	presence: string,
	taskKey?: string,
	session?: { session_mode?: MemberSessionMode; external_session?: ExternalSessionSummary }
): void {
	const ext = session
		? decodeExternalMemberSession(session.session_mode, session.external_session)
		: undefined;
	for (const on of feeds) on.changed(memberId, decodePresence(presence), taskKey, ext);
}

export const presenceApi: PresenceApi = {
	async list(organizationId, signal) {
		signal.throwIfAborted();
		const words = cards();
		const tasks = organizationId === POC_ORG_ID ? POC_CURRENT_TASKS : fixtureTasks();
		const externals = mockExternals();
		const ids = new Set([...Object.keys(words), ...Object.keys(tasks), ...Object.keys(externals)]);
		return decodePresenceCards(
			[...ids].map((id) => ({
				id,
				presence: words[id],
				current_task_id: tasks[id],
				session_mode: externals[id]?.session_mode,
				external_session: externals[id]?.external_session
			}))
		);
	},
	subscribe(_organizationId, on) {
		feeds.add(on);
		queueMicrotask(() => on.relist()); // the real feed's first `ready`
		return () => feeds.delete(on);
	},
	onSessionEnded: () => () => {}
};

export const memberPresence = new MemberPresenceStore(presenceApi);
