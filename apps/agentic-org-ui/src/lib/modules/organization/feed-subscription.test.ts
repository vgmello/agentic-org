import { describe, expect, it, vi } from 'vitest';
import type { OrgFeedNotice, Position } from '$lib/proto';
import type { EventStreamHandlers, Subscription } from '$lib/platform/http/events';
import { createGatewayOrgFeed, type OrgFeedSession } from './feed-subscription';

function makeHarness(initialSession?: OrgFeedSession) {
	let session = initialSession;
	const positions = new Map<string, Position>();
	const stateListeners = new Set<
		(state: { kind: string; reauth?: unknown; session?: OrgFeedSession }) => void
	>();
	const endedListeners = new Set<() => void>();
	const calls: {
		subscriptions: readonly Subscription[];
		handlers: EventStreamHandlers;
		stop: ReturnType<typeof vi.fn>;
	}[] = [];

	const feed = createGatewayOrgFeed({
		getSession: () => session,
		subscribeEvents: (subscriptions, handlers) => {
			const stop = vi.fn();
			calls.push({ subscriptions, handlers, stop });
			return stop;
		},
		onStateChanged: (listener) => {
			stateListeners.add(listener);
			return () => stateListeners.delete(listener);
		},
		onSessionEnded: (listener) => {
			endedListeners.add(listener);
			return () => endedListeners.delete(listener);
		},
		shownPosition: (orgId) => positions.get(orgId)
	});

	return {
		feed,
		calls,
		positions,
		setSession(next: OrgFeedSession | undefined) {
			session = next;
		},
		publishState(state: { kind: string; reauth?: unknown; session?: OrgFeedSession }) {
			if (state.kind === 'signed-in') session = state.session;
			if (state.kind === 'signed-out') session = undefined;
			for (const listener of stateListeners) listener(state);
		},
		endSession() {
			session = undefined;
			for (const listener of endedListeners) listener();
		}
	};
}

const sessionA: OrgFeedSession = {
	instance_id: 'inst-1',
	organizations: [{ org_id: 'org-1' }]
};

describe('createGatewayOrgFeed (TASK-403)', () => {
	it('subscribes to the organization feed with the shown resume cursor and emits changed on org.changed only', () => {
		const h = makeHarness(sessionA);
		h.positions.set('org-1', { epoch: 2, seq: 14 });
		const notices: OrgFeedNotice[] = [];

		const stop = h.feed.onFeed((n) => notices.push(n));
		expect(h.calls).toHaveLength(1);
		expect(h.calls[0].subscriptions).toEqual([
			{
				scope: { kind: 'organization', instance_id: 'inst-1', org_id: 'org-1' },
				feed: 'organization',
				cursor: 'org:org-1:2:14'
			}
		]);

		const { handlers } = h.calls[0];
		// Ready marks org live.
		void handlers.onReady?.({
			type: 'ready',
			subscriptions: [
				{
					scope: { kind: 'organization', instance_id: 'inst-1', org_id: 'org-1' },
					feed: 'organization',
					cursor: 'org:org-1:2:14'
				}
			]
		});
		expect(h.feed.feedLive('org-1')).toBe(true);
		expect(notices).toEqual([{ kind: 'live', organization_id: 'org-1', live: true }]);

		// Inbox change on the organization feed must NOT trigger an organization snapshot refresh.
		void handlers.onChange?.({
			type: 'change',
			scope: { kind: 'organization', instance_id: 'inst-1', org_id: 'org-1' },
			feed: 'organization',
			cursor: 'org:org-1:2:14',
			event: 'inbox.changed',
			data: { kind: 'ask' }
		});
		expect(notices).toHaveLength(1);

		// Member hired via CLI emits org.changed with the new generation cursor.
		void handlers.onChange?.({
			type: 'change',
			scope: { kind: 'organization', instance_id: 'inst-1', org_id: 'org-1' },
			feed: 'organization',
			cursor: 'org:org-1:2:15',
			event: 'org.changed',
			data: { position: { epoch: 2, seq: 15 }, command_id: 'cmd-hire', changes: [] }
		});
		expect(notices[1]).toEqual({
			kind: 'changed',
			organization_id: 'org-1',
			position: { epoch: 2, seq: 15 }
		});

		// Fallback to payload position when cursor is opaque; fallback to resync if neither parses.
		void handlers.onChange?.({
			type: 'change',
			scope: { kind: 'organization', instance_id: 'inst-1', org_id: 'org-1' },
			feed: 'organization',
			cursor: 'opaque',
			event: 'org.changed',
			data: { position: { epoch: 2, seq: 16 } }
		});
		expect(notices[2]).toEqual({
			kind: 'changed',
			organization_id: 'org-1',
			position: { epoch: 2, seq: 16 }
		});

		void handlers.onChange?.({
			type: 'change',
			scope: { kind: 'organization', instance_id: 'inst-1', org_id: 'org-1' },
			feed: 'organization',
			cursor: 'opaque',
			event: 'org.changed',
			data: {}
		});
		expect(notices[3]).toEqual({ kind: 'resync', organization_id: 'org-1' });

		stop();
		expect(h.calls[0].stop).toHaveBeenCalledOnce();
	});

	it('emits resync on gateway resync frames and tracks unavailable/retry state', () => {
		const h = makeHarness(sessionA);
		const notices: OrgFeedNotice[] = [];
		const stop = h.feed.onFeed((n) => notices.push(n));

		void h.calls[0].handlers.onResync?.({
			type: 'resync',
			scope: { kind: 'organization', instance_id: 'inst-1', org_id: 'org-1' },
			feed: 'organization',
			reason: 'snapshot_required'
		});
		void h.calls[0].handlers.onUnavailable?.({
			type: 'unavailable',
			scope: { kind: 'organization', instance_id: 'inst-1', org_id: 'org-1' },
			feed: 'organization',
			error: { code: 'unavailable', message: 'office offline' }
		});

		expect(notices).toEqual([
			{ kind: 'resync', organization_id: 'org-1' },
			{ kind: 'live', organization_id: 'org-1', live: false }
		]);
		expect(h.feed.feedLive('org-1')).toBe(false);

		h.feed.retryFeed('org-1');
		expect(h.calls[0].stop).toHaveBeenCalledOnce();
		expect(h.calls).toHaveLength(2);
		stop();
	});

	it('dynamically subscribes newly opened organizations, reconnects on reauth, and cleans up on sign-out', () => {
		const h = makeHarness(sessionA);
		const stop = h.feed.onFeed(() => {});
		expect(h.calls).toHaveLength(1);

		// Calling feedLive for an already-subscribed org does not reopen the stream.
		h.feed.feedLive('org-1');
		expect(h.calls).toHaveLength(1);

		// Switching to a newly created org not yet in session.organizations subscribes to it.
		h.positions.set('org-2', { epoch: 1, seq: 1 });
		h.feed.feedLive('org-2');
		expect(h.calls).toHaveLength(2);
		expect(h.calls[0].stop).toHaveBeenCalledOnce();
		expect(h.calls[1].subscriptions.map((s) => (s.scope as { org_id: string }).org_id)).toEqual([
			'org-1',
			'org-2'
		]);

		// Reauth publishes a new session object and reopens with latest cursors.
		const sessionB: OrgFeedSession = {
			instance_id: 'inst-1',
			organizations: [{ org_id: 'org-1' }, { org_id: 'org-2' }]
		};
		h.publishState({ kind: 'signed-in', session: sessionB });
		expect(h.calls).toHaveLength(3);
		expect(h.calls[1].stop).toHaveBeenCalledOnce();

		// Pending reauth republish with same session does not churn the stream.
		h.publishState({ kind: 'signed-in', session: sessionB, reauth: 'session_ended' });
		expect(h.calls).toHaveLength(3);

		// Sign-out / session end tears down stream and clears live state.
		h.endSession();
		expect(h.calls[2].stop).toHaveBeenCalledOnce();
		expect(h.feed.feedLive('org-1')).toBeUndefined();
		h.feed.retryFeed('org-1');
		stop();

		// Signing in as Account B must never inherit org-1 or org-2 from Account A or signed-out probes.
		const sessionAccountB: OrgFeedSession = {
			instance_id: 'inst-1',
			organizations: [{ org_id: 'org-b' }]
		};
		h.publishState({ kind: 'signed-in', session: sessionAccountB });
		const stopB = h.feed.onFeed(() => {});
		expect(h.calls).toHaveLength(4);
		expect(h.calls[3].subscriptions.map((s) => (s.scope as { org_id: string }).org_id)).toEqual([
			'org-b'
		]);
		stopB();
	});
});
