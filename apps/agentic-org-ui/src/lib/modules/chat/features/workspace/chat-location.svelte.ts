import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import type { ChatState, ChatView } from '$lib/modules/messaging';
import type { LinkedChatThread } from '$lib/modules/messaging/api';
import type { ChatApi } from '../../api';
import { linkedThreadIn, urlLocation } from '../../helpers';
import type { ChatLocation } from '../../types';
import {
	buildChatPlaceUrl,
	computeQueryNavigation,
	resolveChatLocation,
	type ResolvedLocationTarget
} from './chat-workspace-helpers';

export type MessageLinkStatus = 'opening' | 'missing' | 'retry';

type Place = {
	view: ChatView;
	title: string;
	threadRoot?: string;
	query: string;
	hasRoot: boolean;
};
type Target = { id: string; conversation?: string };

export class ChatLocationController {
	#pending = $state.raw<URL>();
	#settledTitle = $state('Chat');
	#status = $state<MessageLinkStatus>();
	#boundMessage = $state.raw<LinkedChatThread>();
	#target: Target | undefined;
	#request: AbortController | undefined;
	#lastSearch: string | undefined;

	constructor(
		private readonly opts: {
			api: Pick<ChatApi, 'resolveMessageLink'>;
			organizationId: () => string;
			chatState: () => ChatState | undefined;
			place: () => Place;
			apply: (target: ResolvedLocationTarget) => void;
			queryChanged: (value: string) => void;
			loadLinked: () => void;
			navigate: (next: URL, options: Parameters<typeof goto>[1]) => Promise<void>;
		}
	) {}

	get pending() {
		return this.#pending;
	}
	get search() {
		return (this.#pending ?? page.url).search;
	}
	get status() {
		return this.#status;
	}
	get requiresBoundMessage() {
		const link = linkedThreadIn(this.search);
		const bound = this.#boundMessage;
		return (
			!!link &&
			!!bound &&
			link.conversationId === bound.conversationId &&
			link.rootId === bound.rootId &&
			link.messageId === bound.messageId
		);
	}
	get title() {
		return !this.#pending || page.url.href === this.#pending.href
			? this.opts.place().title
			: this.#settledTitle;
	}

	cancel() {
		this.#request?.abort();
		this.#request = undefined;
		this.#target = undefined;
		this.#status = undefined;
	}

	openFromUrl() {
		this.#lastSearch = this.search;
		this.open(urlLocation(this.search));
	}

	routeChanged(search: string, pending: URL | undefined): boolean {
		if (search === this.#lastSearch || (pending && search !== pending.search)) return false;
		this.#lastSearch = search;
		if (!pending) this.open(urlLocation(search));
		return true;
	}

	open(loc: ChatLocation, normalizeAnchor = true) {
		const state = this.opts.chatState();
		const result: ResolvedLocationTarget | undefined = state
			? resolveChatLocation(state, loc)
			: loc.thread && loc.conversation
				? {
						view: { type: 'conversation', id: loc.conversation },
						query: loc.query ?? '',
						threadRoot: loc.thread
					}
				: undefined;
		const unresolved =
			result?.unresolvedMessage ?? (!state && !loc.thread ? loc.message : undefined);
		if (unresolved) {
			if (this.#target?.id !== unresolved || this.#target.conversation !== loc.conversation) {
				this.opts.apply(result ?? { view: { type: 'mentions' }, query: loc.query ?? '' });
				void this.#lookup({ id: unresolved, conversation: loc.conversation });
			}
			return;
		}
		this.cancel();
		if (!result) return;
		if (result.redirectInbox) {
			void goto(resolve('/inbox'), { replaceState: true });
			return;
		}
		this.opts.apply(result);
		if (
			normalizeAnchor &&
			loc.message &&
			!loc.thread &&
			result.threadRoot &&
			!this.opts.place().hasRoot
		)
			this.write(loc.message, true);
	}

	retry = () => {
		if (this.#target) void this.#lookup(this.#target);
	};

	async #lookup(target: Target) {
		this.cancel();
		this.#target = target;
		const request = new AbortController();
		this.#request = request;
		this.#status = 'opening';
		const org = this.opts.organizationId();
		const generation = appSession.sessionGeneration;
		const current = () => {
			const loc = urlLocation(this.search);
			return (
				this.#request === request &&
				!request.signal.aborted &&
				org === this.opts.organizationId() &&
				generation === appSession.sessionGeneration &&
				loc.message === target.id &&
				loc.conversation === target.conversation &&
				!loc.thread
			);
		};
		try {
			const link = await this.opts.api.resolveMessageLink?.(org, target.id, request.signal);
			if (!current()) return;
			if (!link) {
				this.#status = 'missing';
				return;
			}
			const loc = urlLocation(this.search);
			this.open({ ...loc, conversation: link.conversationId, thread: link.rootId }, false);
			this.#boundMessage = link;
			this.write(target.id, true);
			if (linkedThreadIn(this.search)) this.opts.loadLinked();
		} catch {
			if (current()) this.#status = 'retry';
		} finally {
			if (this.#request === request) this.#request = undefined;
		}
	}

	write(messageId?: string, replaceState?: boolean) {
		const { view, threadRoot, query } = this.opts.place();
		this.#navigate(
			buildChatPlaceUrl(this.#pending ?? page.url, view, threadRoot, query, messageId),
			{ replaceState }
		);
	}

	changeQuery(value: string) {
		const nav = computeQueryNavigation(
			value,
			page.url,
			this.#pending,
			page.state as Record<string, unknown> & { chatSearchEntry?: true }
		);
		if (nav.kind === 'back') return history.back();
		this.opts.queryChanged(value);
		this.#navigate(nav.next, { replaceState: nav.replaceState, state: nav.state });
	}

	#navigate(next: URL, options: { replaceState?: boolean; state?: typeof page.state } = {}) {
		if (next.href === (this.#pending ?? page.url).href) return;
		this.#settledTitle = this.opts.place().title;
		this.#pending = next;
		void this.opts
			.navigate(next, {
				...options,
				replaceState: options.replaceState || next.href === page.url.href,
				keepFocus: true,
				noScroll: true
			})
			.finally(() => {
				if (this.#pending === next) this.#pending = undefined;
			});
	}
}
