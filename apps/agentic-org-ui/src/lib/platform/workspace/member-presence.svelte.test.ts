// @vitest-environment vitest-client-environment
import { flushSync } from 'svelte';
import { describe, expect, it, vi } from 'vitest';
import type { ExternalSessionSummary, PresenceCards, PresenceId } from './presence';

import {
	MemberPresenceStore,
	OrgPresence,
	type PresenceApi,
	type PresenceFeedHandlers
} from './member-presence.svelte';

function fakeApi() {
	const lists: Array<{
		signal: AbortSignal;
		resolve: (c: PresenceCards) => void;
		reject: (e: unknown) => void;
	}> = [];
	let feed: PresenceFeedHandlers | undefined;
	let ended: (() => void) | undefined;
	const unsubscribe = vi.fn();
	const api: PresenceApi = {
		list: (_org, signal) =>
			new Promise((resolve, reject) => lists.push({ signal, resolve, reject })),
		subscribe: (_org, on) => {
			feed = on;
			// Like the event stream: `ready` arrives after subscribing and asks for a list.
			queueMicrotask(() => on.relist());
			return unsubscribe;
		},
		onSessionEnded: (listener) => {
			ended = listener;
			return () => {};
		}
	};
	return { api, lists, unsubscribe, feed: () => feed!, endSession: () => ended!() };
}

const w = (
	words: Record<string, PresenceId>,
	tasks: Record<string, string> = {},
	externalSessions: Record<string, ExternalSessionSummary> = {}
): PresenceCards => ({
	words,
	tasks,
	externalSessions
});

const EXT_ACTIVE: ExternalSessionSummary = {
	harness: 'Claude Code',
	connected_office_id: 'office-hq',
	connected_office_name: 'HQ',
	lease_state: 'active',
	lease_expires_at: '2026-12-05T20:00:00.000Z'
};

const EXT_EXPIRING: ExternalSessionSummary = {
	...EXT_ACTIVE,
	lease_state: 'expiring'
};
const settle = () => new Promise((r) => setTimeout(r, 0));

describe('OrgPresence', () => {
	it("start lists once: the feed's ready asks for the list", async () => {
		const f = fakeApi();
		new OrgPresence('org-1', f.api).start();
		await settle();
		expect(f.lists).toHaveLength(1);
	});

	it('lists, then applies presence_changed events', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.lists[0].resolve(w({ kai: 'working', ana: 'available' }));
		await settle();
		expect(org.cards.words).toEqual({ kai: 'working', ana: 'available' });
		f.feed().changed('kai', 'needs_you');
		f.feed().changed('ana', undefined);
		expect(org.cards.words).toEqual({ kai: 'needs_you' });
	});

	it('keeps current task keys from the list and presence_changed events', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.lists[0].resolve(w({ kai: 'working' }, { kai: 'T-A1' }));
		await settle();
		expect(org.cards.tasks).toEqual({ kai: 'T-A1' });
		f.feed().changed('ana', 'working', 'T-A2');
		f.feed().changed('kai', 'available', undefined);
		expect(org.cards.tasks).toEqual({ ana: 'T-A2' });
	});

	it("a list started before an event but resolved after it keeps that member's newer presence and task", async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.feed().changed('kai', 'needs_you', 'T-A9');
		f.feed().changed('ana', undefined);
		f.lists[0].resolve(
			w({ kai: 'working', ana: 'available', bo: 'available' }, { kai: 'T-A1', ana: 'T-A3' })
		);
		await settle();
		expect(org.cards.words).toEqual({ kai: 'needs_you', bo: 'available' });
		expect(org.cards.tasks).toEqual({ kai: 'T-A9' });
		// A later list is authoritative again for events that predate it.
		f.feed().relist();
		await settle();
		f.lists[1].resolve(w({ kai: 'working' }, { kai: 'T-A1' }));
		await settle();
		expect(org.cards.words).toEqual({ kai: 'working' });
	});

	it('re-lists on resync, aborting the superseded list and ignoring its late answer', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.feed().relist();
		expect(f.lists).toHaveLength(2);
		expect(f.lists[0].signal.aborted).toBe(true);
		f.lists[1].resolve(w({ kai: 'paused' }));
		f.lists[0].resolve(w({ kai: 'working' }));
		await settle();
		expect(org.cards.words).toEqual({ kai: 'paused' });
	});

	it('a failed list claims nothing', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.lists[0].resolve(w({ kai: 'working' }));
		await settle();
		f.feed().relist();
		f.lists[1].reject(new Error('403'));
		await settle();
		expect(org.cards.words).toEqual({});
	});

	it('updates and revokes externalSessions live on presence_changed without extra fetches', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.lists[0].resolve(w({ kai: 'working' }, {}, { kai: EXT_ACTIVE }));
		await settle();
		expect(org.cards.ready).toBe(true);
		expect(org.cards.externalSessions).toEqual({ kai: EXT_ACTIVE });

		// Live lease transition to expiring
		f.feed().changed('kai', 'working', 'T-A705', EXT_EXPIRING);
		expect(org.cards.externalSessions).toEqual({ kai: EXT_EXPIRING });

		// Live revocation clears external session immediately
		f.feed().changed('kai', 'paused', undefined, undefined);
		expect(org.cards.externalSessions).toEqual({});
		expect(f.lists).toHaveLength(1);
	});

	it('preserves a live external revocation arriving during an in-flight list', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.feed().changed('kai', 'paused', undefined, undefined);
		f.lists[0].resolve(w({ kai: 'working' }, {}, { kai: EXT_ACTIVE }));
		await settle();
		expect(org.cards.externalSessions).toEqual({});
	});

	it('stop unsubscribes, aborts the list and drops late events', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		org.stop();
		expect(f.unsubscribe).toHaveBeenCalledOnce();
		expect(f.lists[0].signal.aborted).toBe(true);
		f.lists[0].resolve(w({ kai: 'working' }));
		f.feed().changed('kai', 'working');
		f.feed().relist();
		await settle();
		expect(org.cards.words).toEqual({});
		expect(f.lists).toHaveLength(1);
	});
});

describe('MemberPresenceStore', () => {
	it('a reader opens one feed per organization; session end clears it and closing the reader stops it', async () => {
		const f = fakeApi();
		const store = new MemberPresenceStore(f.api);
		let seen: Readonly<Record<string, PresenceId>> = {};
		const close = $effect.root(() => {
			$effect(() => {
				seen = store.words('org-1');
			});
		});
		flushSync();
		await settle();
		expect(f.lists).toHaveLength(1);
		f.lists[0].resolve(w({ kai: 'working' }));
		await settle();
		flushSync();
		expect(seen).toEqual({ kai: 'working' });
		f.endSession();
		flushSync();
		expect(f.unsubscribe).toHaveBeenCalledOnce();
		expect(seen).toEqual({});

		// A new reader opens a fresh feed; closing it stops that feed.
		const reopen = $effect.root(() => {
			$effect(() => {
				seen = store.words('org-1');
			});
		});
		flushSync();
		await settle();
		expect(f.lists).toHaveLength(2);
		reopen();
		close();
		await settle();
		expect(f.unsubscribe).toHaveBeenCalledTimes(2);
		expect(f.lists[1].signal.aborted).toBe(true);
	});
});
