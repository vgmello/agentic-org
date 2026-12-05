import { tick } from 'svelte';
import {
	BOUNDARY_GAP,
	bandFor,
	clearSliver,
	computeEarlierAsksAbove,
	jumpToEarlierAsk,
	releaseCutMessageHeader,
	setSpacer,
	snapToAsk,
	syncCutMessageHeader,
	syncStuckDayHeaders,
	type EarlierAsksState
} from './chat-scroll-ergonomics';

export {
	bandFor,
	clearSliver,
	computeEarlierAsksAbove,
	jumpToEarlierAsk,
	releaseCutMessageHeader,
	setSpacer,
	snapToAsk,
	syncCutMessageHeader,
	syncStuckDayHeaders,
	type EarlierAsksState
};

export interface FeedScrollState {
	hasNewer: boolean;
	unseenCount: number;
}

/** Distance (px) from the bottom within which the feed stays pinned to incoming messages. */
export const PIN_THRESHOLD = 48;

function distanceFromBottom(
	el: Pick<HTMLElement, 'scrollHeight' | 'scrollTop' | 'clientHeight'>
): number {
	return Math.max(0, el.scrollHeight - el.scrollTop - el.clientHeight);
}

function isNearBottom(
	el: Pick<HTMLElement, 'scrollHeight' | 'scrollTop' | 'clientHeight'>,
	threshold = PIN_THRESHOLD
): boolean {
	return distanceFromBottom(el) <= threshold;
}

const activeControllers = new WeakMap<HTMLElement, FeedScrollController>();

/**
 * Computes whether messages extend below the visible fold of `listEl`,
 * plus the count of messages wholly below the fold (`N newer messages` vs `Jump to latest`).
 */
export function computeNewerBelow(listEl: HTMLElement): FeedScrollState {
	const msgs = listEl.querySelectorAll<HTMLElement>('[data-testid="message"]');
	const last = msgs[msgs.length - 1];
	if (!last) return { hasNewer: false, unseenCount: 0 };
	const bottom = listEl.getBoundingClientRect().bottom;
	const hasNewer = last.getBoundingClientRect().bottom > bottom + 1;
	if (!hasNewer) return { hasNewer: false, unseenCount: 0 };
	let unseenCount = 0;
	for (const m of msgs) {
		if (m.getBoundingClientRect().top >= bottom - 1) unseenCount += 1;
	}
	return { hasNewer: true, unseenCount };
}

/**
 * Positions a deep-linked or pinned message cleanly below any sticky day header band
 * (roughly one-third down the viewport, or just below the sticky day band if tall).
 */
export function scrollMessageBelowStickyHeader(
	listEl: HTMLElement | (() => HTMLElement | undefined) | undefined,
	messageId: string | undefined
): void {
	if (!messageId) return;
	void tick().then(() => {
		const initialList = typeof listEl === 'function' ? listEl() : listEl;
		const scope: ParentNode = initialList ?? document;
		const el = scope.querySelector<HTMLElement>(`[data-id="${CSS.escape(messageId)}"]`);
		if (!el) return;
		const container =
			initialList ?? el.closest<HTMLElement>('[data-testid="message-list"]') ?? undefined;
		if (!container || container.clientHeight <= 0) {
			el.scrollIntoView({ block: 'center' });
			return;
		}
		const band = bandFor(container, el);
		const elTop =
			el.getBoundingClientRect().top - container.getBoundingClientRect().top + container.scrollTop;
		const desiredOffset = Math.max(
			BOUNDARY_GAP + band,
			(container.clientHeight - el.offsetHeight) / 3
		);
		setSpacer(container, 0);
		container.scrollTop = Math.max(0, Math.round(elTop - desiredOffset));
		activeControllers.get(container)?.syncAfterProgrammaticScroll();
		syncStuckDayHeaders(container);
		syncCutMessageHeader(container);
	});
}

/**
 * Scrolls to the latest message, syncs stuck day headers, and moves temporary focus
 * to the newest message so keyboard users are not dropped to `document.body`.
 */
export function jumpToLatestMessage(listEl: HTMLElement | undefined): void {
	if (!listEl) return;
	setSpacer(listEl, 0);
	const controller = activeControllers.get(listEl);
	if (controller) controller.pinToBottom();
	else listEl.scrollTop = listEl.scrollHeight;
	syncStuckDayHeaders(listEl);
	syncCutMessageHeader(listEl);
	const msgs = listEl.querySelectorAll<HTMLElement>('[data-testid="message"]');
	const last = msgs[msgs.length - 1];
	if (!last) return;
	const temporary = last.tabIndex < 0 && !last.hasAttribute('tabindex');
	if (temporary) last.tabIndex = -1;
	last.focus({ preventScroll: true });
	if (temporary) {
		const clear = () => {
			if (last.getAttribute('tabindex') === '-1') last.removeAttribute('tabindex');
		};
		if (document.activeElement === last) last.addEventListener('blur', clear, { once: true });
		else clear();
	}
}

export interface FeedScrollActionParams {
	active: boolean;
	conversationId?: string;
	hasDeepLink?: boolean;
	highlight?: string;
	latestPendingKey?: number;
	version: string;
	onState: (state: FeedScrollState) => void;
	onEarlierAsks?: (state: EarlierAsksState) => void;
}

/**
 * Tracks whether a chat message feed is pinned to the bottom across scroll events,
 * conversation switches, own sends, deep links, and late content/container resizes.
 *
 * Pinning is determined from prior scroll/navigation state rather than measuring
 * `scrollHeight` after a tall incoming message has already been inserted into the DOM.
 */
export class FeedScrollController {
	#pinnedToBottom = false;
	#pendingSnap = false;
	#needsOpeningSettle = false;
	#active = false;
	#conversationId: string | undefined;
	#highlight: string | undefined;
	#latestPendingKey = 0;
	#version = '';
	#lastScrollTop = 0;
	#lastScrollHeight = 0;
	#lastClientHeight = 0;

	constructor(
		private readonly node: Pick<HTMLElement, 'scrollTop' | 'scrollHeight' | 'clientHeight'>,
		initial: Omit<FeedScrollActionParams, 'onState'>
	) {
		this.update(initial);
	}

	get pinnedToBottom(): boolean {
		return this.#pinnedToBottom;
	}

	#layoutExpanded(): boolean {
		return (
			this.node.scrollHeight > this.#lastScrollHeight ||
			this.node.clientHeight < this.#lastClientHeight
		);
	}

	#recordMetrics(): void {
		const maxScrollTop = Math.max(0, this.node.scrollHeight - this.node.clientHeight);
		this.#lastScrollTop = Math.min(this.node.scrollTop, maxScrollTop);
		this.#lastScrollHeight = this.node.scrollHeight;
		this.#lastClientHeight = this.node.clientHeight;
	}

	#snapToBottom(): void {
		this.node.scrollTop = this.node.scrollHeight;
		this.#recordMetrics();
	}

	pinToBottom(): void {
		this.#pinnedToBottom = true;
		if (this.#active) {
			this.#pendingSnap = true;
			this.#snapToBottom();
		}
	}

	consumeOpeningSettle(): boolean {
		if (!this.#needsOpeningSettle) return false;
		this.#needsOpeningSettle = false;
		return true;
	}

	syncAfterProgrammaticScroll(): void {
		this.#pendingSnap = false;
		this.#needsOpeningSettle = false;
		this.#pinnedToBottom = isNearBottom(this.node, PIN_THRESHOLD);
		this.#recordMetrics();
	}

	/**
	 * Applies a new render snapshot (conversation switch, incoming message, own send, or deep link).
	 * Returns `true` when the feed snapped to the bottom.
	 */
	update(next: Omit<FeedScrollActionParams, 'onState'>): boolean {
		const nextPendingKey = next.latestPendingKey ?? 0;
		if (!next.active) {
			this.#active = false;
			this.#conversationId = undefined;
			this.#highlight = undefined;
			this.#latestPendingKey = 0;
			this.#version = next.version;
			this.#pinnedToBottom = false;
			this.#pendingSnap = false;
			return false;
		}

		const enteredConversation = !this.#active || next.conversationId !== this.#conversationId;
		this.#active = true;
		this.#conversationId = next.conversationId;

		if (enteredConversation) {
			this.#highlight = next.highlight;
			this.#latestPendingKey = nextPendingKey;
			this.#version = next.version;
			this.#pinnedToBottom = !next.hasDeepLink;
			this.#needsOpeningSettle = !next.hasDeepLink;
			if (this.#pinnedToBottom) {
				this.#pendingSnap = true;
				this.#snapToBottom();
				return true;
			}
			this.#pendingSnap = false;
			this.#recordMetrics();
			return false;
		}

		const jumpedToHighlight = Boolean(next.highlight && next.highlight !== this.#highlight);
		const ownSendAdded = nextPendingKey > this.#latestPendingKey;
		const versionChanged = next.version !== this.#version;
		const layoutExpanded = this.#layoutExpanded();

		this.#highlight = next.highlight;
		this.#latestPendingKey = nextPendingKey;
		this.#version = next.version;

		if (jumpedToHighlight) {
			this.#pinnedToBottom = false;
			this.#pendingSnap = false;
			this.#recordMetrics();
			return false;
		}

		if (ownSendAdded) {
			this.#pinnedToBottom = true;
			this.#pendingSnap = true;
			this.#snapToBottom();
			return true;
		}

		if (this.#pinnedToBottom && (versionChanged || layoutExpanded)) {
			this.#pendingSnap = true;
			this.#snapToBottom();
			return true;
		}

		this.#recordMetrics();
		return false;
	}

	/**
	 * Handles a native `scroll` event.
	 * User upward scroll past `PIN_THRESHOLD` unpins immediately; scrolling back within
	 * `PIN_THRESHOLD` re-pins. Pure content growth or viewport shrink without upward scroll
	 * preserves an active bottom pin.
	 */
	onScroll(): boolean {
		if (!this.#active) return false;
		const scrolledUp = this.node.scrollTop < this.#lastScrollTop;
		if (scrolledUp) this.#pendingSnap = false;
		if (isNearBottom(this.node, PIN_THRESHOLD)) {
			this.#pinnedToBottom = true;
			if (distanceFromBottom(this.node) <= 1) this.#pendingSnap = false;
			this.#recordMetrics();
			return false;
		}
		if (this.#pinnedToBottom && !scrolledUp && this.#layoutExpanded()) {
			this.#pendingSnap = true;
			this.#snapToBottom();
			return true;
		}
		this.#pinnedToBottom = false;
		this.#pendingSnap = false;
		this.#recordMetrics();
		return false;
	}

	/**
	 * Handles container or content height changes (e.g. late-loading images/attachments).
	 */
	onResize(): boolean {
		if (!this.#active) return false;
		if (this.#pinnedToBottom) {
			this.#pendingSnap = true;
			this.#snapToBottom();
			return true;
		}
		this.#recordMetrics();
		return false;
	}

	/**
	 * Called before computing below-fold state in `requestAnimationFrame` so a pending snap
	 * or newly expanded layout settles flush at the bottom without yanking user scroll-up.
	 */
	syncBeforeMeasure(): boolean {
		if (!this.#active || !this.#pinnedToBottom) {
			this.#pendingSnap = false;
			return false;
		}
		const shouldSnap = this.#pendingSnap || this.#layoutExpanded();
		this.#pendingSnap = false;
		if (shouldSnap && distanceFromBottom(this.node) > 1) {
			this.#snapToBottom();
			return true;
		}
		this.#recordMetrics();
		return false;
	}
}

export function syncFeedAfterAskJump(listEl: HTMLElement | undefined): void {
	if (!listEl) return;
	activeControllers.get(listEl)?.syncAfterProgrammaticScroll();
}

/**
 * Svelte action tracking bottom-pin auto-scroll, sticky day & cut-message headers,
 * earlier open asks above the fold, and below-fold unread messages.
 * Cancels any pending `requestAnimationFrame` on unmount (zero `$effect`).
 */
export function trackFeedScroll(node: HTMLElement, initial: FeedScrollActionParams) {
	let params = initial;
	let rafId: number | undefined;
	let lastState: FeedScrollState | undefined;
	let lastAsks: EarlierAsksState | undefined;
	let observedContent: HTMLElement | null = null;
	const controller = new FeedScrollController(node, initial);
	activeControllers.set(node, controller);

	const emit = (next: FeedScrollState) => {
		if (
			lastState &&
			lastState.hasNewer === next.hasNewer &&
			lastState.unseenCount === next.unseenCount
		)
			return;
		lastState = next;
		params.onState(next);
	};

	const emitAsks = (next: EarlierAsksState) => {
		if (!params.onEarlierAsks) return;
		if (
			lastAsks &&
			lastAsks.count === next.count &&
			lastAsks.nearestId === next.nearestId &&
			lastAsks.nearestTitle === next.nearestTitle
		) {
			return;
		}
		lastAsks = next;
		params.onEarlierAsks(next);
	};

	const measure = () => {
		rafId = undefined;
		if (!node.isConnected) return;
		if (!params.active) {
			emit({ hasNewer: false, unseenCount: 0 });
			emitAsks({ count: 0 });
			return;
		}
		controller.syncBeforeMeasure();
		syncStuckDayHeaders(node);
		syncCutMessageHeader(node);
		if (controller.consumeOpeningSettle()) {
			const settledSliver = clearSliver(node);
			const settledAsk = snapToAsk(node);
			if (settledSliver || settledAsk) {
				controller.syncAfterProgrammaticScroll();
			}
		}
		emit(computeNewerBelow(node));
		emitAsks(computeEarlierAsksAbove(node));
	};

	const schedule = () => {
		if (rafId !== undefined) cancelAnimationFrame(rafId);
		rafId = requestAnimationFrame(measure);
	};

	const onScroll = () => {
		releaseCutMessageHeader(node);
		controller.onScroll();
		schedule();
	};
	node.addEventListener('scroll', onScroll, { passive: true });

	let ro: ResizeObserver | undefined;
	const syncContentObserver = () => {
		if (!ro) return;
		const nextContent = params.active
			? node.querySelector<HTMLElement>('[data-chat-feed-content]')
			: null;
		if (nextContent === observedContent) return;
		if (observedContent) ro.unobserve(observedContent);
		observedContent = nextContent;
		if (observedContent) ro.observe(observedContent);
	};

	if (typeof ResizeObserver !== 'undefined') {
		ro = new ResizeObserver(() => {
			controller.onResize();
			schedule();
		});
		ro.observe(node);
		syncContentObserver();
	}
	schedule();

	return {
		update(next: FeedScrollActionParams) {
			const resetSpacer =
				next.conversationId !== params.conversationId ||
				(next.latestPendingKey ?? 0) > (params.latestPendingKey ?? 0);
			params = next;
			if (resetSpacer) setSpacer(node, 0);
			controller.update(next);
			syncContentObserver();
			schedule();
		},
		destroy() {
			if (rafId !== undefined) {
				cancelAnimationFrame(rafId);
				rafId = undefined;
			}
			activeControllers.delete(node);
			node.removeEventListener('scroll', onScroll);
			ro?.disconnect();
			observedContent = null;
		}
	};
}
