import { afterEach, describe, expect, it, vi } from 'vitest';
import {
	bandFor,
	clearSliver,
	computeEarlierAsksAbove,
	jumpToEarlierAsk,
	releaseCutMessageHeader,
	snapToAsk,
	syncCutMessageHeader,
	syncStuckDayHeaders
} from './chat-scroll-ergonomics';

function rect(top: number, bottom: number): DOMRect {
	return {
		top,
		bottom,
		left: 0,
		right: 500,
		width: 500,
		height: bottom - top,
		x: 0,
		y: top,
		toJSON: () => ({})
	};
}

function fakeStyle() {
	const props = new Map<string, string>();
	return {
		props,
		setProperty(name: string, value: string) {
			props.set(name, value);
		}
	};
}

function fakeNode(initialRect: DOMRect, extra: Record<string, unknown> = {}) {
	let currentRect = initialRect;
	const classes = new Set<string>();
	const attrs = new Map<string, string>();
	const listeners = new Map<string, () => void>();
	const node = {
		offsetHeight: initialRect.height,
		tabIndex: -1,
		dataset: {} as Record<string, string>,
		setRect(next: DOMRect) {
			currentRect = next;
			node.offsetHeight = next.height;
		},
		getBoundingClientRect: () => currentRect,
		classList: {
			add(name: string) {
				classes.add(name);
			},
			remove(name: string) {
				classes.delete(name);
			},
			toggle(name: string, force?: boolean) {
				const on = force ?? !classes.has(name);
				if (on) classes.add(name);
				else classes.delete(name);
				return on;
			},
			contains(name: string) {
				return classes.has(name);
			}
		},
		hasAttribute: (name: string) => attrs.has(name),
		getAttribute: (name: string) => attrs.get(name) ?? null,
		removeAttribute: (name: string) => {
			attrs.delete(name);
		},
		addEventListener: (type: string, cb: () => void) => {
			listeners.set(type, cb);
		},
		focus: vi.fn(),
		...extra
	};
	return node;
}

describe('chat-scroll-ergonomics', () => {
	afterEach(() => {
		vi.unstubAllGlobals();
	});

	it('sets --chat-band to 0px on Today and to the pinned older-day band height otherwise', () => {
		const older = fakeNode(rect(100, 128));
		const today = fakeNode(rect(240, 248));
		const style = fakeStyle();
		const list = {
			scrollTop: 150,
			style,
			getBoundingClientRect: () => rect(100, 500),
			querySelector: (sel: string) => {
				if (sel === '.chat-day.is-today') return today;
				if (sel === '.chat-day.is-stuck')
					return older.classList.contains('is-stuck') ? older : null;
				return null;
			},
			querySelectorAll: (sel: string) => (sel === '.chat-day:not(.is-today)' ? [older] : [])
		} as unknown as HTMLElement;

		syncStuckDayHeaders(list);
		expect(older.classList.contains('is-stuck')).toBe(true);
		expect(style.props.get('--chat-band')).toBe('28px');

		// Once Today divider reaches top, older band hides and --chat-band drops to 0px (zero gap).
		today.setRect(rect(100, 108));
		syncStuckDayHeaders(list);
		expect(older.classList.contains('is-stuck')).toBe(false);
		expect(older.classList.contains('is-past')).toBe(true);
		expect(style.props.get('--chat-band')).toBe('0px');
	});

	it('bandFor returns 0 for elements after Today and olderBandOf for earlier elements', () => {
		const older = fakeNode(rect(0, 28));
		const todayMsg = fakeNode(rect(200, 260));
		const olderMsg = fakeNode(rect(40, 100));
		const today = fakeNode(rect(180, 188), {
			compareDocumentPosition: (target: unknown) => (target === todayMsg ? 4 : 2)
		});
		const list = {
			querySelector: (sel: string) => {
				if (sel === '.chat-day.is-today') return today;
				if (sel === '.chat-day:not(.is-today)') return older;
				return null;
			}
		} as unknown as HTMLElement;

		expect(bandFor(list, todayMsg as unknown as HTMLElement)).toBe(0);
		expect(bandFor(list, olderMsg as unknown as HTMLElement)).toBe(28);
	});

	it('marks the cut message with .is-cut and releases it once scrolled back into view', () => {
		const msg1 = fakeNode(rect(60, 220));
		const msg2 = fakeNode(rect(230, 310));
		const style = fakeStyle();
		const list = {
			style,
			getBoundingClientRect: () => rect(100, 500),
			querySelector: (sel: string) => {
				if (sel === '[data-testid="message"].is-cut') {
					return [msg1, msg2].find((m) => m.classList.contains('is-cut')) ?? null;
				}
				return null;
			},
			querySelectorAll: (sel: string) => {
				if (sel === '[data-testid="message"].is-cut') {
					return [msg1, msg2].filter((m) => m.classList.contains('is-cut'));
				}
				if (sel === '[data-testid="message"]') return [msg1, msg2];
				return [];
			}
		} as unknown as HTMLElement;

		const cut = syncCutMessageHeader(list);
		expect(cut).toBe(msg1);
		expect(msg1.classList.contains('is-cut')).toBe(true);
		expect(msg2.classList.contains('is-cut')).toBe(false);

		msg1.setRect(rect(100, 260));
		releaseCutMessageHeader(list);
		expect(msg1.classList.contains('is-cut')).toBe(false);
	});

	it('skips .is-cut when the scrollport is too short for a sticky author header and body', () => {
		const hd = fakeNode(rect(100, 180));
		const msg = fakeNode(rect(40, 260), {
			querySelector: (sel: string) => (sel === '[data-msg-hd]' ? hd : null)
		});
		const style = fakeStyle();
		const list = {
			clientHeight: 140,
			style,
			getBoundingClientRect: () => rect(100, 240),
			querySelector: () => null,
			querySelectorAll: (sel: string) => (sel === '[data-testid="message"]' ? [msg] : [])
		} as unknown as HTMLElement;

		expect(syncCutMessageHeader(list)).toBeNull();
		expect(msg.classList.contains('is-cut')).toBe(false);
	});

	it('clearSliver advances past a cut message when only a thin attachment sliver shows', () => {
		const hd = fakeNode(rect(100, 124));
		const atts = fakeNode(rect(90, 150)); // shown = 150 - 100 - 24 = 26px <= 56px
		const msg = fakeNode(rect(60, 156), {
			querySelector: (sel: string) => (sel === '[data-msg-hd]' ? hd : atts)
		});
		msg.classList.add('is-cut');
		const style = fakeStyle();
		const list = {
			scrollTop: 400,
			scrollHeight: 900,
			clientHeight: 500,
			dataset: {},
			style,
			getBoundingClientRect: () => rect(100, 600),
			querySelector: (sel: string) => (sel === '[data-testid="message"].is-cut' ? msg : null),
			querySelectorAll: (sel: string) => (sel === '[data-testid="message"]' ? [msg] : [])
		} as unknown as HTMLElement;

		expect(clearSliver(list)).toBe(true);
		expect(list.scrollTop).toBe(464); // 400 + (156 - 100 + 8)
		expect(style.props.get('--chat-spacer')).toBe('64px');
	});

	it('snapToAsk snaps a cut newest open ask to its start so title and actions show together', () => {
		const hd = fakeNode(rect(100, 124));
		const prompt = fakeNode(rect(110, 160));
		const card = fakeNode(rect(104, 260), {
			querySelector: (sel: string) => (sel === '[data-ask-prompt]' ? prompt : null)
		});
		const msg = fakeNode(rect(80, 270), {
			querySelector: (sel: string) => (sel === '[data-msg-hd]' ? hd : card)
		});
		const style = fakeStyle();
		const list = {
			scrollTop: 300,
			scrollHeight: 900,
			clientHeight: 500,
			dataset: {},
			style,
			getBoundingClientRect: () => rect(100, 600),
			querySelector: () => null,
			querySelectorAll: (sel: string) => (sel === '[data-testid="message"]' ? [msg] : [])
		} as unknown as HTMLElement;

		expect(snapToAsk(list)).toBe(true);
		// yOf = 80 - 100 + 300 = 280; minus BOUNDARY_GAP(8) = 272
		expect(list.scrollTop).toBe(272);
	});

	it('computes earlier open asks above the fold and jumps with focus to the nearest one', () => {
		const prompt1 = fakeNode(rect(-220, -180), {
			textContent: 'Approve release 0.2\nMore details'
		});
		const card1 = fakeNode(rect(-240, -140), {
			dataset: { askId: 'ask-1' },
			querySelector: (sel: string) => (sel === '[data-ask-prompt]' ? prompt1 : null)
		});
		const prompt2 = fakeNode(rect(-60, -20), { textContent: 'Pick rollout window' });
		const msg2 = fakeNode(rect(-90, 40));
		const card2 = fakeNode(rect(-70, 20), {
			dataset: { askId: 'ask-2' },
			querySelector: (sel: string) => (sel === '[data-ask-prompt]' ? prompt2 : null),
			closest: () => msg2
		});
		const style = fakeStyle();
		const list = {
			scrollTop: 400,
			style,
			getBoundingClientRect: () => rect(100, 600),
			querySelector: () => null,
			querySelectorAll: (sel: string) => (sel.includes('ask-card') ? [card1, card2] : [])
		} as unknown as HTMLElement;

		vi.stubGlobal('document', { activeElement: null });

		expect(computeEarlierAsksAbove(list)).toEqual({
			count: 2,
			nearestId: 'ask-2',
			nearestTitle: 'Pick rollout window'
		});

		expect(jumpToEarlierAsk(list)).toBe(true);
		// msg2.top(-90) - list.top(100) - 8 = -198; scrollTop = 400 - 198 = 202
		expect(list.scrollTop).toBe(202);
		expect(prompt2.focus).toHaveBeenCalledWith({ preventScroll: true });
	});
});
