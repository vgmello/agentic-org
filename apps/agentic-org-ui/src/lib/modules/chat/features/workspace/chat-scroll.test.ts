import { afterEach, describe, expect, it, vi } from 'vitest';
import {
	FeedScrollController,
	PIN_THRESHOLD,
	computeNewerBelow,
	jumpToLatestMessage,
	scrollMessageBelowStickyHeader,
	syncStuckDayHeaders,
	trackFeedScroll,
	type FeedScrollState
} from './chat-scroll';

function rect(top: number, bottom: number): DOMRect {
	return {
		top,
		bottom,
		left: 0,
		right: 400,
		width: 400,
		height: bottom - top,
		x: 0,
		y: top,
		toJSON: () => ({})
	};
}

function fakeEl(initialRect: DOMRect) {
	let currentRect = initialRect;
	const classes = new Set<string>();
	return {
		setRect(next: DOMRect) {
			currentRect = next;
		},
		getBoundingClientRect: () => currentRect,
		classList: {
			toggle(name: string, force?: boolean) {
				const on = force ?? !classes.has(name);
				if (on) classes.add(name);
				else classes.delete(name);
				return on;
			},
			contains(name: string) {
				return classes.has(name);
			}
		}
	};
}

describe('chat-scroll helpers', () => {
	it('marks older day header stuck at top and hides it once Today reaches top', () => {
		const older = fakeEl(rect(100, 124));
		const today = fakeEl(rect(240, 248));
		const list = {
			scrollTop: 120,
			getBoundingClientRect: () => rect(100, 500),
			querySelector: (sel: string) => (sel === '.chat-day.is-today' ? today : null),
			querySelectorAll: (sel: string) => (sel === '.chat-day:not(.is-today)' ? [older] : [])
		} as unknown as HTMLElement;

		syncStuckDayHeaders(list);
		expect(older.classList.contains('is-stuck')).toBe(true);
		expect(older.classList.contains('is-past')).toBe(false);

		today.setRect(rect(100, 108));
		syncStuckDayHeaders(list);
		expect(older.classList.contains('is-past')).toBe(true);
	});

	it('computes newer below fold and unseen message counts', () => {
		const m1 = fakeEl(rect(100, 220));
		const m2 = fakeEl(rect(360, 460));
		const m3 = fakeEl(rect(470, 550));
		const list = {
			getBoundingClientRect: () => rect(0, 400),
			querySelectorAll: () => [m1, m2, m3]
		} as unknown as HTMLElement;

		expect(computeNewerBelow(list)).toEqual({ hasNewer: true, unseenCount: 1 });

		m2.setRect(rect(200, 300));
		m3.setRect(rect(310, 390));
		expect(computeNewerBelow(list)).toEqual({ hasNewer: false, unseenCount: 0 });
	});

	it('keeps only the latest pinned older-day header visible when multiple older days stick', () => {
		const day1 = fakeEl(rect(100, 128));
		const day2 = fakeEl(rect(100, 128));
		const day3 = fakeEl(rect(260, 288));
		const list = {
			scrollTop: 240,
			getBoundingClientRect: () => rect(100, 500),
			querySelector: () => null,
			querySelectorAll: (sel: string) =>
				sel === '.chat-day:not(.is-today)' ? [day1, day2, day3] : []
		} as unknown as HTMLElement;

		syncStuckDayHeaders(list);
		expect(day1.classList.contains('is-stuck')).toBe(false);
		expect(day1.classList.contains('is-past')).toBe(true);
		expect(day2.classList.contains('is-stuck')).toBe(true);
		expect(day2.classList.contains('is-past')).toBe(false);
		expect(day3.classList.contains('is-stuck')).toBe(false);
		expect(day3.classList.contains('is-past')).toBe(false);
	});

	it('resolves a cold deep-link container via getter after tick and clears sticky band', async () => {
		const day = { ...fakeEl(rect(100, 128)), offsetHeight: 28 };
		const msg = {
			offsetHeight: 60,
			getBoundingClientRect: () => rect(420, 480)
		};
		let mounted: HTMLElement | undefined;
		const list = {
			scrollTop: 0,
			clientHeight: 400,
			getBoundingClientRect: () => rect(100, 500),
			querySelector: (sel: string) => {
				if (sel.includes('m-deep')) return msg;
				if (sel === '.chat-day:not(.is-today)') return day;
				return null;
			},
			querySelectorAll: (sel: string) => (sel === '.chat-day:not(.is-today)' ? [day] : [])
		} as unknown as HTMLElement;

		const prevCss = globalThis.CSS;
		globalThis.CSS = { escape: (v: string) => v } as typeof CSS;
		try {
			scrollMessageBelowStickyHeader(() => mounted, 'm-deep');
			mounted = list;
			await Promise.resolve();
			await Promise.resolve();
			// elTop = 420 - 100 + 0 = 320; desiredOffset = max(36, (400-60)/3 = 113.33) -> scrollTop = 207
			expect(list.scrollTop).toBe(207);
		} finally {
			globalThis.CSS = prevCss;
		}
	});
});

function createScrollableNode(initial: {
	scrollHeight: number;
	clientHeight: number;
	scrollTop?: number;
}) {
	let scrollHeight = initial.scrollHeight;
	let clientHeight = initial.clientHeight;
	let scrollTop = initial.scrollTop ?? 0;
	const clamp = (value: number) =>
		Math.max(0, Math.min(value, Math.max(0, scrollHeight - clientHeight)));
	scrollTop = clamp(scrollTop);

	const listeners = new Map<string, Set<EventListener>>();
	const contentEl = {} as HTMLElement;
	let messageRects: DOMRect[] = [];

	const node = {
		isConnected: true,
		get scrollHeight() {
			return scrollHeight;
		},
		set scrollHeight(value: number) {
			scrollHeight = value;
			scrollTop = clamp(scrollTop);
		},
		get clientHeight() {
			return clientHeight;
		},
		set clientHeight(value: number) {
			clientHeight = value;
			scrollTop = clamp(scrollTop);
		},
		get scrollTop() {
			return scrollTop;
		},
		set scrollTop(value: number) {
			scrollTop = clamp(value);
		},
		getBoundingClientRect: () => rect(0, clientHeight),
		querySelector: (sel: string) => (sel === '[data-chat-feed-content]' ? contentEl : null),
		querySelectorAll: (sel: string) => {
			if (sel === '[data-testid="message"]') {
				return messageRects.map((r) => ({
					...fakeEl(r),
					tabIndex: -1,
					hasAttribute: () => false,
					getAttribute: () => null,
					removeAttribute: () => {},
					focus: () => {},
					addEventListener: () => {}
				}));
			}
			return [];
		},
		addEventListener(type: string, fn: EventListener) {
			let set = listeners.get(type);
			if (!set) {
				set = new Set();
				listeners.set(type, set);
			}
			set.add(fn);
		},
		removeEventListener(type: string, fn: EventListener) {
			listeners.get(type)?.delete(fn);
		},
		dispatchScroll() {
			for (const fn of listeners.get('scroll') ?? []) fn({} as Event);
		},
		setMessages(rects: DOMRect[]) {
			messageRects = rects;
		},
		contentEl
	};

	return node;
}

describe('FeedScrollController', () => {
	it('starts at bottom without a deep link and follows tall (>200px) incoming messages', () => {
		const node = createScrollableNode({ scrollHeight: 1200, clientHeight: 500, scrollTop: 0 });
		const ctrl = new FeedScrollController(node, {
			active: true,
			conversationId: 'conv-1',
			hasDeepLink: false,
			version: 'conv-1:10:m10:0:0:'
		});

		expect(ctrl.pinnedToBottom).toBe(true);
		expect(node.scrollTop).toBe(700);

		// Tall 480px incoming message inflates scrollHeight BEFORE update() runs.
		node.scrollHeight = 1680;
		expect(node.scrollHeight - node.scrollTop - node.clientHeight).toBe(480);

		const snapped = ctrl.update({
			active: true,
			conversationId: 'conv-1',
			hasDeepLink: false,
			version: 'conv-1:11:m11:0:0:'
		});

		expect(snapped).toBe(true);
		expect(ctrl.pinnedToBottom).toBe(true);
		expect(node.scrollTop).toBe(1180);

		// Late-loading image/attachment adds another 360px via ResizeObserver.
		node.scrollHeight = 2040;
		expect(ctrl.onResize()).toBe(true);
		expect(ctrl.pinnedToBottom).toBe(true);
		expect(node.scrollTop).toBe(1540);
	});

	it('does not yank scroll when user scrolls up >48px and re-pins within 48px', () => {
		const node = createScrollableNode({ scrollHeight: 1400, clientHeight: 500 });
		const ctrl = new FeedScrollController(node, {
			active: true,
			conversationId: 'conv-1',
			hasDeepLink: false,
			version: 'conv-1:12:m12:0:0:'
		});
		expect(node.scrollTop).toBe(900);

		// Scroll up 60px (> PIN_THRESHOLD = 48px)
		node.scrollTop = 900 - (PIN_THRESHOLD + 12);
		ctrl.onScroll();
		expect(ctrl.pinnedToBottom).toBe(false);

		// Tall incoming message (+450px) and late image load (+220px) must NOT yank scrollTop.
		node.scrollHeight = 1850;
		expect(
			ctrl.update({
				active: true,
				conversationId: 'conv-1',
				hasDeepLink: false,
				version: 'conv-1:13:m13:0:0:'
			})
		).toBe(false);
		expect(node.scrollTop).toBe(840);

		node.scrollHeight = 2070;
		expect(ctrl.onResize()).toBe(false);
		expect(node.scrollTop).toBe(840);

		// Scroll back within 48px of bottom -> re-pins
		node.scrollTop = 2070 - 500 - 30;
		ctrl.onScroll();
		expect(ctrl.pinnedToBottom).toBe(true);

		// Next tall message follows cleanly to bottom
		node.scrollHeight = 2500;
		expect(
			ctrl.update({
				active: true,
				conversationId: 'conv-1',
				hasDeepLink: false,
				version: 'conv-1:14:m14:0:0:'
			})
		).toBe(true);
		expect(node.scrollTop).toBe(2000);
	});

	it('preserves bottom pin on delayed scroll event after content growth, but unpins on upward scroll', () => {
		const node = createScrollableNode({ scrollHeight: 1000, clientHeight: 400 });
		const ctrl = new FeedScrollController(node, {
			active: true,
			conversationId: 'conv-1',
			hasDeepLink: false,
			version: 'conv-1:5:m5:0:0:'
		});
		expect(node.scrollTop).toBe(600);

		// Content grows by 350px before a queued scroll event arrives (user did not scroll up).
		node.scrollHeight = 1350;
		expect(ctrl.onScroll()).toBe(true);
		expect(ctrl.pinnedToBottom).toBe(true);
		expect(node.scrollTop).toBe(950);

		// Simultaneous content growth AND user upward scroll -> user intent wins.
		node.scrollHeight = 1650;
		node.scrollTop = 880;
		expect(ctrl.onScroll()).toBe(false);
		expect(ctrl.pinnedToBottom).toBe(false);
		expect(node.scrollTop).toBe(880);
	});

	it('re-pins and scrolls to bottom on user own send even when scrolled up', () => {
		const node = createScrollableNode({ scrollHeight: 1500, clientHeight: 500 });
		const ctrl = new FeedScrollController(node, {
			active: true,
			conversationId: 'conv-1',
			hasDeepLink: false,
			latestPendingKey: 0,
			version: 'conv-1:20:m20:0:0:'
		});

		node.scrollTop = 400;
		ctrl.onScroll();
		expect(ctrl.pinnedToBottom).toBe(false);

		// User sends a tall message of their own (+260px).
		node.scrollHeight = 1760;
		expect(
			ctrl.update({
				active: true,
				conversationId: 'conv-1',
				hasDeepLink: false,
				latestPendingKey: 1,
				version: 'conv-1:20:m20:1:1:'
			})
		).toBe(true);
		expect(ctrl.pinnedToBottom).toBe(true);
		expect(node.scrollTop).toBe(1260);
	});

	it('resets pin state cleanly when switching between conversations of different lengths', () => {
		// Start in a short conversation (doesn't overflow yet).
		const node = createScrollableNode({ scrollHeight: 240, clientHeight: 500 });
		const ctrl = new FeedScrollController(node, {
			active: true,
			conversationId: 'conv-short',
			hasDeepLink: false,
			version: 'conv-short:2:m2:0:0:'
		});
		expect(ctrl.pinnedToBottom).toBe(true);
		expect(node.scrollTop).toBe(0);

		// Switch to a long conversation (5000px tall) -> must jump to bottom.
		node.scrollHeight = 5000;
		expect(
			ctrl.update({
				active: true,
				conversationId: 'conv-long',
				hasDeepLink: false,
				version: 'conv-long:80:m80:0:0:'
			})
		).toBe(true);
		expect(ctrl.pinnedToBottom).toBe(true);
		expect(node.scrollTop).toBe(4500);

		// User scrolls up in the long conversation.
		node.scrollTop = 1200;
		ctrl.onScroll();
		expect(ctrl.pinnedToBottom).toBe(false);

		// Switch back to the short conversation -> re-pinned, scrollTop clamped to 0.
		node.scrollHeight = 240;
		expect(
			ctrl.update({
				active: true,
				conversationId: 'conv-short',
				hasDeepLink: false,
				version: 'conv-short:2:m2:0:0:'
			})
		).toBe(true);
		expect(ctrl.pinnedToBottom).toBe(true);
		expect(node.scrollTop).toBe(0);

		// Tall incoming message overflows the short conversation -> follows to bottom.
		node.scrollHeight = 760;
		expect(
			ctrl.update({
				active: true,
				conversationId: 'conv-short',
				hasDeepLink: false,
				version: 'conv-short:3:m3:0:0:'
			})
		).toBe(true);
		expect(node.scrollTop).toBe(260);
	});

	it('does not auto-scroll to bottom when opening a conversation with a ?m= deep link', () => {
		const node = createScrollableNode({ scrollHeight: 2400, clientHeight: 500, scrollTop: 300 });
		const ctrl = new FeedScrollController(node, {
			active: true,
			conversationId: 'conv-1',
			hasDeepLink: true,
			highlight: 'm-old',
			version: 'conv-1:40:m40:0:0:m-old'
		});

		expect(ctrl.pinnedToBottom).toBe(false);
		expect(node.scrollTop).toBe(300);

		// Incoming message must not yank away from the deep-linked message.
		node.scrollHeight = 2800;
		expect(
			ctrl.update({
				active: true,
				conversationId: 'conv-1',
				hasDeepLink: true,
				highlight: 'm-old',
				version: 'conv-1:41:m41:0:0:m-old'
			})
		).toBe(false);
		expect(node.scrollTop).toBe(300);
	});
});

describe('trackFeedScroll action', () => {
	afterEach(() => {
		vi.restoreAllMocks();
		vi.unstubAllGlobals();
	});

	it('tracks unread count accurately when scrolled up and re-pins on jumpToLatestMessage', () => {
		const rafQueue: FrameRequestCallback[] = [];
		let resizeCb: ResizeObserverCallback | undefined;
		const observed = new Set<Element>();

		vi.stubGlobal('document', { activeElement: null });
		vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
			rafQueue.push(cb);
			return rafQueue.length;
		});
		vi.stubGlobal('cancelAnimationFrame', vi.fn());
		vi.stubGlobal(
			'ResizeObserver',
			class {
				constructor(cb: ResizeObserverCallback) {
					resizeCb = cb;
				}
				observe(el: Element) {
					observed.add(el);
				}
				unobserve(el: Element) {
					observed.delete(el);
				}
				disconnect() {
					observed.clear();
				}
			}
		);

		const flushRaf = () => {
			const batch = rafQueue.splice(0);
			for (const cb of batch) cb(performance.now());
		};

		const node = createScrollableNode({ scrollHeight: 1200, clientHeight: 400 });
		node.setMessages([rect(100, 200), rect(220, 390)]);
		const states: FeedScrollState[] = [];

		const action = trackFeedScroll(node as unknown as HTMLElement, {
			active: true,
			conversationId: 'c1',
			hasDeepLink: false,
			version: 'c1:2:m2:0:0:',
			onState: (s) => states.push(s)
		});

		expect(observed.has(node as unknown as Element)).toBe(true);
		expect(observed.has(node.contentEl)).toBe(true);
		expect(node.scrollTop).toBe(800);
		flushRaf();
		expect(states.at(-1)).toEqual({ hasNewer: false, unseenCount: 0 });

		// User scrolls up >48px
		node.scrollTop = 600;
		node.setMessages([rect(100, 200), rect(220, 360), rect(420, 680), rect(690, 960)]);
		node.dispatchScroll();
		flushRaf();
		expect(states.at(-1)).toEqual({ hasNewer: true, unseenCount: 2 });

		// Tall incoming message + image resize while unpinned must keep scrollTop at 600 and bump unseenCount
		node.scrollHeight = 1700;
		node.setMessages([
			rect(100, 200),
			rect(220, 360),
			rect(420, 680),
			rect(690, 960),
			rect(970, 1270)
		]);
		action.update({
			active: true,
			conversationId: 'c1',
			hasDeepLink: false,
			version: 'c1:5:m5:0:0:',
			onState: (s) => states.push(s)
		});
		resizeCb?.([], {} as ResizeObserver);
		flushRaf();
		expect(node.scrollTop).toBe(600);
		expect(states.at(-1)).toEqual({ hasNewer: true, unseenCount: 3 });

		// Jump to latest re-pins; subsequent late-loading image resize follows to bottom
		jumpToLatestMessage(node as unknown as HTMLElement);
		expect(node.scrollTop).toBe(1300);

		node.scrollHeight = 1950;
		resizeCb?.([], {} as ResizeObserver);
		expect(node.scrollTop).toBe(1550);

		action.destroy();
		expect(observed.size).toBe(0);
	});

	it('allows incremental upward scroll (<=48px/frame) and unrelated updates without yanking, syncs programmatic jumps, and cancels pending rAF on destroy', async () => {
		const rafQueue: Array<{ id: number; cb: FrameRequestCallback }> = [];
		let nextRafId = 0;
		const cancelRaf = vi.fn((id: number) => {
			const idx = rafQueue.findIndex((item) => item.id === id);
			if (idx >= 0) rafQueue.splice(idx, 1);
		});

		vi.stubGlobal('document', { activeElement: null });
		vi.stubGlobal('CSS', { escape: (v: string) => v });
		vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
			const id = ++nextRafId;
			rafQueue.push({ id, cb });
			return id;
		});
		vi.stubGlobal('cancelAnimationFrame', cancelRaf);

		const flushRaf = () => {
			const batch = rafQueue.splice(0);
			for (const { cb } of batch) cb(performance.now());
		};

		const pinnedTarget = {
			offsetHeight: 60,
			getBoundingClientRect: () => rect(-900, -840)
		};
		const node = createScrollableNode({ scrollHeight: 1200, clientHeight: 400 });
		const baseQuerySelector = node.querySelector;
		node.querySelector = (sel: string) =>
			sel.includes('m-pin') ? (pinnedTarget as unknown as HTMLElement) : baseQuerySelector(sel);

		const action = trackFeedScroll(node as unknown as HTMLElement, {
			active: true,
			conversationId: 'c1',
			hasDeepLink: false,
			highlight: 'm-pin',
			version: 'c1:10:m10:0:0:m-pin',
			onState: () => {}
		});
		flushRaf();
		expect(node.scrollTop).toBe(800);

		// Multi-frame smooth scroll-up (-20px per frame x3): must NEVER yank back to 800.
		node.scrollTop = 780;
		node.dispatchScroll();
		flushRaf();
		expect(node.scrollTop).toBe(780);

		// Unrelated update (same version & layout) while 20px above bottom must NOT yank to 800.
		action.update({
			active: true,
			conversationId: 'c1',
			hasDeepLink: false,
			highlight: 'm-pin',
			version: 'c1:10:m10:0:0:m-pin',
			onState: () => {}
		});
		flushRaf();
		expect(node.scrollTop).toBe(780);

		node.scrollTop = 760;
		node.dispatchScroll();
		flushRaf();
		expect(node.scrollTop).toBe(760);

		// Crosses >48px threshold -> unpins; tall incoming message must NOT yank.
		node.scrollTop = 740;
		node.dispatchScroll();
		flushRaf();
		expect(node.scrollTop).toBe(740);

		node.scrollHeight = 1600;
		action.update({
			active: true,
			conversationId: 'c1',
			hasDeepLink: false,
			highlight: 'm-pin',
			version: 'c1:11:m11:0:0:m-pin',
			onState: () => {}
		});
		flushRaf();
		expect(node.scrollTop).toBe(740);

		// Re-pin via Jump to latest, then programmatically re-jump to the already-highlighted pinned message.
		jumpToLatestMessage(node as unknown as HTMLElement);
		expect(node.scrollTop).toBe(1200);
		flushRaf();

		scrollMessageBelowStickyHeader(node as unknown as HTMLElement, 'm-pin');
		await Promise.resolve();
		await Promise.resolve();
		const jumpedTop = node.scrollTop;
		expect(jumpedTop).toBeLessThan(1150);

		// Tall incoming message after programmatic jump must NOT yank back to bottom.
		node.scrollHeight = 2000;
		action.update({
			active: true,
			conversationId: 'c1',
			hasDeepLink: false,
			highlight: 'm-pin',
			version: 'c1:12:m12:0:0:m-pin',
			onState: () => {}
		});
		expect(node.scrollTop).toBe(jumpedTop);

		// Destroy while rAF from update() is still queued -> must cancel pending rAF.
		const pendingId = rafQueue.at(-1)?.id;
		expect(pendingId).toBeDefined();
		action.destroy();
		expect(cancelRaf).toHaveBeenCalledWith(pendingId);
	});
});
