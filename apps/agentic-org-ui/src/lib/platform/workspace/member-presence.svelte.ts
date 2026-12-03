import { createSubscriber } from 'svelte/reactivity';
import type { PresenceId } from './presence';

export interface PresenceFeedHandlers {
	/** One member's new word; undefined when the office sent a word this build doesn't know. */
	changed: (memberId: string, presence: PresenceId | undefined) => void;
	/** Events are hints with no replay: called after every (re)subscription is ready and after a resync, including the first. */
	relist: () => void;
}

export interface PresenceApi {
	list(organizationId: string, signal: AbortSignal): Promise<Record<string, PresenceId>>;
	subscribe(organizationId: string, on: PresenceFeedHandlers): () => void;
	onSessionEnded(listener: () => void): () => void;
}

type Words = Readonly<Record<string, PresenceId>>;
const NONE: Words = Object.freeze({});

/** One organization's presence: listed whenever the feed asks (its first ready included), then kept by its events. */
export class OrgPresence {
	words: Words = NONE;
	#list: AbortController | undefined;
	#stop: (() => void) | undefined;

	constructor(
		private readonly organizationId: string,
		private readonly api: PresenceApi,
		private readonly publish: (words: Words) => void = () => {}
	) {}

	start(): void {
		const stop = this.api.subscribe(this.organizationId, {
			changed: (id, presence) => {
				if (this.#stop !== stop) return;
				const next = { ...this.words };
				if (presence) next[id] = presence;
				else delete next[id];
				this.#set(next);
			},
			relist: () => {
				if (this.#stop === stop) void this.#relist();
			}
		});
		this.#stop = stop;
	}

	async #relist(): Promise<void> {
		this.#list?.abort();
		const request = (this.#list = new AbortController());
		let words = NONE;
		try {
			words = await this.api.list(this.organizationId, request.signal);
		} catch {
			// Unreadable presence claims nothing.
		}
		if (this.#list === request) this.#set(words);
	}

	#set(words: Words): void {
		this.words = words;
		this.publish(words);
	}

	stop(): void {
		this.#stop?.();
		this.#stop = undefined;
		this.#list?.abort();
		this.#list = undefined;
		if (this.words !== NONE) this.#set(NONE);
	}
}

/**
 * Member presence from the office, one copy per organization for every screen. Reading `words` from a component or
 * effect opens the organization's feed; it closes when nothing reads it any more, and on session end. No polling.
 */
export class MemberPresenceStore {
	// Created here, outside any reader, so every reader tracks it.
	#words = $state.raw<Readonly<Record<string, Words>>>({});
	// Plain record on purpose: readers track `#words`, never the feed bookkeeping.
	#orgs: Record<string, { feed: OrgPresence; track: () => void }> = {};

	#sessionBound = false;

	constructor(private readonly api: PresenceApi) {}

	words(organizationId: string): Words {
		if (!this.#sessionBound) {
			this.#sessionBound = true;
			this.api.onSessionEnded(() => {
				for (const { feed } of Object.values(this.#orgs)) feed.stop();
				this.#orgs = {};
			});
		}
		let org = this.#orgs[organizationId];
		if (!org) {
			const feed = new OrgPresence(organizationId, this.api, (words) => {
				this.#words = { ...this.#words, [organizationId]: words };
			});
			const track = createSubscriber(() => {
				feed.start();
				return () => feed.stop();
			});
			org = { feed, track };
			this.#orgs[organizationId] = org;
		}
		org.track();
		return this.#words[organizationId] ?? NONE;
	}
}
