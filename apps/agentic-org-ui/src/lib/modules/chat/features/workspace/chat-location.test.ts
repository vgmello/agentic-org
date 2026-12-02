import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { LinkedChatThread } from '$lib/modules/messaging';
import { ChatLocationController } from './chat-location.svelte';
import type { ResolvedLocationTarget } from './chat-workspace-helpers';

const app = vi.hoisted(() => ({
	page: { url: new URL('http://localhost/chat'), state: {} as Record<string, unknown> },
	sessionEnded: new Set<() => void>(),
	goto: vi.fn(async () => undefined)
}));

vi.mock('$app/state', () => ({ page: app.page }));
vi.mock('$app/navigation', () => ({ goto: app.goto }));
vi.mock('$app/paths', () => ({ resolve: (path: string) => path }));
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		onSessionEnded: (listener: () => void) => {
			app.sessionEnded.add(listener);
			return () => app.sessionEnded.delete(listener);
		}
	}
}));

type Lookup = {
	messageId: string;
	signal: AbortSignal;
	reply: PromiseWithResolvers<LinkedChatThread | undefined>;
};

/** A location controller on `/chat{search}` whose message-link lookups wait for the test. */
function openOn(search: string) {
	app.page.url = new URL(`http://localhost/chat${search}`);
	const lookups: Lookup[] = [];
	let organizationId = 'org-a';
	let applied: ResolvedLocationTarget | undefined;
	const apply = vi.fn((target: ResolvedLocationTarget) => (applied = target));
	const navigate = vi.fn(async (next: URL) => {
		app.page.url = next;
	});
	const loadLinked = vi.fn();
	const location = new ChatLocationController({
		api: {
			resolveMessageLink: (_org, messageId, signal) => {
				const reply = Promise.withResolvers<LinkedChatThread | undefined>();
				lookups.push({ messageId, signal, reply });
				return reply.promise;
			}
		},
		organizationId: () => organizationId,
		chatState: () => undefined,
		place: () => ({
			view: applied?.view ?? { type: 'mentions' },
			title: 'Chat',
			threadRoot: applied?.threadRoot,
			query: '',
			hasRoot: false
		}),
		apply,
		queryChanged: vi.fn(),
		loadLinked,
		navigate
	});
	location.openFromUrl();
	return {
		location,
		lookups,
		apply,
		navigate,
		loadLinked,
		switchOrganization: (next: string) => (organizationId = next)
	};
}

async function settle() {
	for (let i = 0; i < 6; i += 1) await Promise.resolve();
}

const appliedThreadRoots = (apply: ReturnType<typeof openOn>['apply']) =>
	apply.mock.calls.map(([target]) => target.threadRoot).filter(Boolean);

beforeEach(() => {
	app.sessionEnded.clear();
	app.goto.mockClear();
});

describe('ChatLocationController message-link lookups', () => {
	it('aborts a superseded lookup and ignores its late answer', async () => {
		const { location, lookups, apply, navigate, loadLinked } = openOn('?m=msg-1');
		expect(lookups.map(({ messageId }) => messageId)).toEqual(['msg-1']);
		expect(lookups[0].signal.aborted).toBe(false);
		expect(location.status).toBe('opening');

		app.page.url = new URL('http://localhost/chat?m=msg-2');
		expect(location.routeChanged('?m=msg-2', undefined)).toBe(true);
		expect(lookups.map(({ messageId }) => messageId)).toEqual(['msg-1', 'msg-2']);
		expect(lookups[0].signal.aborted).toBe(true);
		expect(lookups[1].signal.aborted).toBe(false);

		lookups[0].reply.resolve({ conversationId: 'c-1', rootId: 'root-1' });
		await settle();
		expect(appliedThreadRoots(apply)).toEqual([]);
		expect(navigate).not.toHaveBeenCalled();
		expect(location.status).toBe('opening');

		lookups[1].reply.resolve({ conversationId: 'c-2', rootId: 'root-2' });
		await settle();
		expect(apply).toHaveBeenLastCalledWith({
			view: { type: 'conversation', id: 'c-2' },
			query: '',
			threadRoot: 'root-2'
		});
		expect(navigate).toHaveBeenCalledOnce();
		const opened = navigate.mock.calls[0][0].searchParams;
		expect([opened.get('c'), opened.get('thread'), opened.get('m')]).toEqual([
			'c-2',
			'root-2',
			'msg-2'
		]);
		expect(loadLinked).toHaveBeenCalledOnce();
		expect(location.status).toBeUndefined();
	});

	it('retry() aborts the lookup in flight for the same message and ignores its late answer', async () => {
		const { location, lookups, navigate } = openOn('?m=msg-1');
		location.retry();
		expect(lookups.map(({ messageId }) => messageId)).toEqual(['msg-1', 'msg-1']);
		expect(lookups[0].signal.aborted).toBe(true);
		expect(lookups[1].signal.aborted).toBe(false);

		lookups[0].reply.resolve({ conversationId: 'c-stale', rootId: 'root-stale' });
		await settle();
		expect(navigate).not.toHaveBeenCalled();
		expect(location.status).toBe('opening');

		lookups[1].reply.resolve({ conversationId: 'c-1', rootId: 'root-1' });
		await settle();
		expect(navigate).toHaveBeenCalledOnce();
		expect(navigate.mock.calls[0][0].searchParams.get('c')).toBe('c-1');
	});

	it('cancel() aborts the lookup in flight; its late failure never asks to retry', async () => {
		const { location, lookups, navigate } = openOn('?m=msg-1');
		location.cancel();
		expect(lookups[0].signal.aborted).toBe(true);
		expect(location.status).toBeUndefined();

		lookups[0].reply.reject(new DOMException('The read was cancelled.', 'AbortError'));
		await settle();
		expect(location.status).toBeUndefined();
		expect(navigate).not.toHaveBeenCalled();
	});

	it.each([
		{ change: 'the session ends', outcome: 'answer' },
		{ change: 'the session ends', outcome: 'failure' },
		{ change: 'the organization changes', outcome: 'answer' },
		{ change: 'the organization changes', outcome: 'failure' }
	] as const)('ignores a late $outcome after $change', async ({ change, outcome }) => {
		const { location, lookups, apply, navigate, loadLinked, switchOrganization } =
			openOn('?m=msg-1');
		const sessionEnds = change === 'the session ends';
		if (sessionEnds) for (const listener of [...app.sessionEnded]) listener();
		else switchOrganization('org-b');
		expect(lookups[0].signal.aborted).toBe(sessionEnds);

		if (outcome === 'answer') lookups[0].reply.resolve({ conversationId: 'c-1', rootId: 'root-1' });
		else lookups[0].reply.reject(new Error('The office did not answer.'));
		await settle();
		expect(appliedThreadRoots(apply)).toEqual([]);
		expect(navigate).not.toHaveBeenCalled();
		expect(loadLinked).not.toHaveBeenCalled();
		// Session end cancels the lookup; an organization switch leaves it to the next location.
		expect(location.status).toBe(sessionEnds ? undefined : 'opening');
		expect(app.sessionEnded.size).toBe(0);
	});

	it('reports retry for the current lookup, then retries with a fresh signal and reports missing', async () => {
		const { location, lookups } = openOn('?m=msg-1');
		lookups[0].reply.reject(new Error('The office did not answer.'));
		await settle();
		expect(location.status).toBe('retry');

		location.retry();
		expect(lookups).toHaveLength(2);
		expect(lookups[1].messageId).toBe('msg-1');
		expect(lookups[1].signal).not.toBe(lookups[0].signal);
		expect(lookups[1].signal.aborted).toBe(false);
		expect(location.status).toBe('opening');

		lookups[1].reply.resolve(undefined);
		await settle();
		expect(location.status).toBe('missing');
	});
});
