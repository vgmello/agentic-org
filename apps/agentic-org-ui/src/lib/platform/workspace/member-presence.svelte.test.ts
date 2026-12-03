// @vitest-environment vitest-client-environment
import { flushSync } from 'svelte';
import { describe, expect, it, vi } from 'vitest';
import type { PresenceId } from './presence';

import {
	MemberPresenceStore,
	OrgPresence,
	type PresenceApi,
	type PresenceFeedHandlers
} from './member-presence.svelte';

function fakeApi() {
	const lists: Array<{
		signal: AbortSignal;
		resolve: (w: Record<string, PresenceId>) => void;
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
		f.lists[0].resolve({ kai: 'working', ana: 'available' });
		await settle();
		expect(org.words).toEqual({ kai: 'working', ana: 'available' });
		f.feed().changed('kai', 'needs_you');
		f.feed().changed('ana', undefined);
		expect(org.words).toEqual({ kai: 'needs_you' });
	});

	it('re-lists on resync, aborting the superseded list and ignoring its late answer', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.feed().relist();
		expect(f.lists).toHaveLength(2);
		expect(f.lists[0].signal.aborted).toBe(true);
		f.lists[1].resolve({ kai: 'paused' });
		f.lists[0].resolve({ kai: 'working' });
		await settle();
		expect(org.words).toEqual({ kai: 'paused' });
	});

	it('a failed list claims nothing', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		f.lists[0].resolve({ kai: 'working' });
		await settle();
		f.feed().relist();
		f.lists[1].reject(new Error('403'));
		await settle();
		expect(org.words).toEqual({});
	});

	it('stop unsubscribes, aborts the list and drops late events', async () => {
		const f = fakeApi();
		const org = new OrgPresence('org-1', f.api);
		org.start();
		await settle();
		org.stop();
		expect(f.unsubscribe).toHaveBeenCalledOnce();
		expect(f.lists[0].signal.aborted).toBe(true);
		f.lists[0].resolve({ kai: 'working' });
		f.feed().changed('kai', 'working');
		f.feed().relist();
		await settle();
		expect(org.words).toEqual({});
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
		f.lists[0].resolve({ kai: 'working' });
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
