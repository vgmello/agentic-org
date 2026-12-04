import { createSubscriber, SvelteMap } from 'svelte/reactivity';
import type { ExternalSessionSummary, PresenceCards, PresenceId } from './presence';

export interface PresenceFeedHandlers {
	/** One member's new word (undefined when unknown), current task key, and validated external session (undefined when non-external). */
	changed: (
		memberId: string,
		presence: PresenceId | undefined,
		taskKey?: string,
		externalSession?: ExternalSessionSummary
	) => void;
	/** Events are hints with no replay: called after every (re)subscription is ready and after a resync, including the first. */
	relist: () => void;
}

export interface PresenceApi {
	list(organizationId: string, signal: AbortSignal): Promise<PresenceCards>;
	subscribe(organizationId: string, on: PresenceFeedHandlers): () => void;
	onSessionEnded(listener: () => void): () => void;
}

type Words = Readonly<Record<string, PresenceId>>;
type Tasks = Readonly<Record<string, string>>;
type ExternalSessions = Readonly<Record<string, ExternalSessionSummary>>;
type Cards = Readonly<{
	words: Words;
	tasks: Tasks;
	externalSessions: ExternalSessions;
	ready: boolean;
}>;
const NONE: Cards = Object.freeze({
	words: Object.freeze({}),
	tasks: Object.freeze({}),
	externalSessions: Object.freeze({}),
	ready: false
});

/** One organization's presence: listed whenever the feed asks (its first ready included), then kept by its events. */
export class OrgPresence {
	cards: Cards = NONE;
	#list: AbortController | undefined;
	#stop: (() => void) | undefined;
	// Arrival order: each event takes the next number; a list remembers the number current when it started.
	#clock = 0;
	#eventAt = new SvelteMap<string, number>();

	constructor(
		private readonly organizationId: string,
		private readonly api: PresenceApi,
		private readonly publish: (cards: Cards) => void = () => {}
	) {}

	start(): void {
		const stop = this.api.subscribe(this.organizationId, {
			changed: (id, presence, taskKey, externalSession) => {
				if (this.#stop !== stop) return;
				this.#eventAt.set(id, ++this.#clock);
				const words = { ...this.cards.words };
				const tasks = { ...this.cards.tasks };
				const externalSessions = { ...this.cards.externalSessions };
				if (presence) words[id] = presence;
				else delete words[id];
				if (taskKey) tasks[id] = taskKey;
				else delete tasks[id];
				if (externalSession) externalSessions[id] = externalSession;
				else delete externalSessions[id];
				this.#set({ words, tasks, externalSessions, ready: this.cards.ready });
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
		const startedAt = this.#clock;
		let cards: PresenceCards = NONE;
		let listed = false;
		try {
			cards = await this.api.list(this.organizationId, request.signal);
			listed = true;
		} catch {
			// Unreadable presence claims nothing.
		}
		if (this.#list !== request) return;
		// An event that arrived after this list started is newer than the list's snapshot: it keeps its member.
		const words = { ...cards.words };
		const tasks = { ...cards.tasks };
		const externalSessions = { ...(cards.externalSessions ?? {}) };
		for (const [id, at] of this.#eventAt) {
			if (at <= startedAt) {
				this.#eventAt.delete(id);
				continue;
			}
			const word = this.cards.words[id];
			const task = this.cards.tasks[id];
			const external = this.cards.externalSessions[id];
			if (word) words[id] = word;
			else delete words[id];
			if (task) tasks[id] = task;
			else delete tasks[id];
			if (external) externalSessions[id] = external;
			else delete externalSessions[id];
		}
		this.#set({ words, tasks, externalSessions, ready: listed });
	}

	#set(cards: Cards): void {
		this.cards = cards;
		this.publish(cards);
	}

	stop(): void {
		this.#stop?.();
		this.#stop = undefined;
		this.#list?.abort();
		this.#list = undefined;
		this.#eventAt.clear();
		if (this.cards !== NONE) this.#set(NONE);
	}
}

/**
 * Member presence from the office, one copy per organization for every screen. Reading `words`, `tasks`, or `externalSessions`
 * from a component or effect opens the organization's feed; it closes when nothing reads it any more, and on session end. No polling.
 */
export class MemberPresenceStore {
	// Created here, outside any reader, so every reader tracks it.
	#cards = $state.raw<Readonly<Record<string, Cards>>>({});
	// Plain record on purpose: readers track `#cards`, never the feed bookkeeping.
	#orgs: Record<string, { feed: OrgPresence; track: () => void }> = {};

	#sessionBound = false;

	constructor(private readonly api: PresenceApi) {}

	words(organizationId: string): Words {
		return this.#read(organizationId).words;
	}

	/** Current task keys by member id: the task each agent's live turn serves. */
	tasks(organizationId: string): Tasks {
		return this.#read(organizationId).tasks;
	}

	/** Active external (BYOA) session summaries by member id, decoded fail-closed. */
	externalSessions(organizationId: string): ExternalSessions {
		return this.#read(organizationId).externalSessions;
	}

	/** Whether an authoritative presence list has loaded for this organization. */
	ready(organizationId: string): boolean {
		return this.#read(organizationId).ready;
	}

	#read(organizationId: string): Cards {
		if (!this.#sessionBound) {
			this.#sessionBound = true;
			this.api.onSessionEnded(() => {
				for (const { feed } of Object.values(this.#orgs)) feed.stop();
				this.#orgs = {};
			});
		}
		let org = this.#orgs[organizationId];
		if (!org) {
			const feed = new OrgPresence(organizationId, this.api, (cards) => {
				this.#cards = { ...this.#cards, [organizationId]: cards };
			});
			const track = createSubscriber(() => {
				feed.start();
				return () => feed.stop();
			});
			org = { feed, track };
			this.#orgs[organizationId] = org;
		}
		org.track();
		return this.#cards[organizationId] ?? NONE;
	}
}
