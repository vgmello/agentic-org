import { render } from 'svelte/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ExternalSessionSummary, OrgSnapshot } from '$lib/proto';
import RemoteMemberTooltip from './RemoteMemberTooltip.svelte';
import {
	buildRemoteMemberCardData,
	computeTooltipPosition,
	formatLeaseDetail
} from './remote-member-tip';
import { attachRemoteTipBootstrap } from './remote-tip-bootstrap';
import {
	REMOTE_TIP_DELAY_MS,
	REMOTE_TIP_ID,
	RemoteTipController,
	clearRemoteTipAria,
	setRemoteTipAria
} from './remote-tip-controller';

const SNAPSHOT: OrgSnapshot = {
	position: { epoch: 1, seq: 1 },
	teams: [
		{ id: 't-ui', name: 'UI', slug: 'ui', version: 1 },
		{
			id: 't-core',
			name: 'Core Platform',
			slug: 'core-platform',
			lead_member_id: 'ada',
			version: 1
		}
	],
	members: [
		{
			id: 'ada',
			kind: 'agent',
			name: 'Ada',
			home_team_id: 't-ui',
			agent: {
				role: 'engineer',
				title: 'Engineer',
				runtime: 'claude_code',
				messaging_name: 'ada',
				status: 'active',
				home: '/private/home/ada'
			},
			version: 1
		}
	],
	projects: [
		{ id: 'p-1', key: 'AO', name: 'Agentic Org', version: 1 },
		{ id: 'p-2', key: 'ARC', name: 'Old Archive', archived: true, version: 1 },
		{ id: 'p-3', key: 'UX', name: 'Design System', version: 1 }
	],
	project_teams: [
		{ id: 'pt-1', project_id: 'p-1', team_id: 't-ui', version: 1 },
		{ id: 'pt-2', project_id: 'p-2', team_id: 't-ui', version: 1 },
		{ id: 'pt-3', project_id: 'p-3', team_id: 't-core', version: 1 }
	]
};

const EXT_ACTIVE: ExternalSessionSummary = {
	harness: 'Claude Code',
	connected_office_id: 'off-1',
	connected_office_name: 'HQ',
	lease_state: 'active',
	lease_expires_at: '2026-12-05T12:00:00.000Z'
};

describe('buildRemoteMemberCardData', () => {
	it('fails closed when externalSession is undefined', () => {
		expect(
			buildRemoteMemberCardData({
				memberId: 'ada',
				snapshot: SNAPSHOT,
				externalSession: undefined,
				presence: 'working',
				focusTaskKey: 'T-A705'
			})
		).toBeUndefined();
	});

	it('builds teams, non-archived allocated projects, focus, mode, office, and lease without host/workspace paths', () => {
		const now = Date.parse('2026-12-05T08:00:00.000Z');
		const card = buildRemoteMemberCardData({
			memberId: 'ada',
			snapshot: SNAPSHOT,
			externalSession: EXT_ACTIVE,
			presence: 'working',
			focusTaskKey: 'T-A705',
			now
		});
		expect(card).toEqual({
			memberId: 'ada',
			presenceLabel: 'Working',
			presenceTone: 'accent',
			teamNames: ['UI', 'Core Platform'],
			projectNames: ['Agentic Org', 'Design System'],
			focusTaskKey: 'T-A705',
			modeText: 'External · Claude Code',
			officeText: 'Connected to HQ',
			leaseText: 'Active · expires in 4 h',
			leaseTone: 'ok'
		});
		expect(JSON.stringify(card)).not.toContain('/private/home/ada');
	});

	it('omits harness gracefully when absent and formats expiring/expired lease tones', () => {
		const now = Date.parse('2026-12-05T11:57:00.000Z');
		const expiring = buildRemoteMemberCardData({
			memberId: 'ada',
			snapshot: SNAPSHOT,
			externalSession: {
				connected_office_id: 'off-1',
				connected_office_name: 'Satellite West',
				lease_state: 'expiring',
				lease_expires_at: '2026-12-05T12:00:00.000Z'
			},
			now
		});
		expect(expiring?.modeText).toBe('External');
		expect(expiring?.presenceLabel).toBe('Connected');
		expect(expiring?.leaseTone).toBe('warn');
		expect(expiring?.leaseText).toBe('Expiring · 3 min left');

		expect(formatLeaseDetail('expired', 'not-a-date', now)).toBe('Expired');
		const expired = buildRemoteMemberCardData({
			memberId: 'ada',
			externalSession: {
				connected_office_id: 'off-1',
				connected_office_name: 'HQ',
				lease_state: 'expired',
				lease_expires_at: '2026-12-05T10:00:00.000Z'
			},
			now
		});
		expect(expired?.leaseTone).toBe('bad');
		expect(expired?.leaseText).toContain('Expired');
	});
});

describe('computeTooltipPosition', () => {
	it('clamps right overflow and flips above anchor when bottom overflows', () => {
		const pos = computeTooltipPosition(
			{ left: 900, top: 680, bottom: 710 },
			{ width: 310, height: 180 },
			{ width: 1000, height: 760 }
		);
		expect(pos.left).toBe(1000 - 310 - 10);
		expect(pos.top).toBe(680 - 180 - 8);
	});
});

describe('RemoteMemberTooltip SSR', () => {
	it('renders accessible role="tooltip" markup with structured rows', () => {
		const previewCard = buildRemoteMemberCardData({
			memberId: 'ada',
			snapshot: SNAPSHOT,
			externalSession: EXT_ACTIVE,
			presence: 'working',
			focusTaskKey: 'T-A705',
			now: Date.parse('2026-12-05T08:00:00.000Z')
		});
		const { body } = render(RemoteMemberTooltip, {
			props: { organizationId: 'org-1', snapshot: SNAPSHOT, previewCard }
		});
		expect(body).toContain(`id="${REMOTE_TIP_ID}"`);
		expect(body).toContain('role="tooltip"');
		expect(body).toContain('External hybrid');
		expect(body).toContain('Teams');
		expect(body).toContain('UI, Core Platform');
		expect(body).toContain('Projects');
		expect(body).toContain('Agentic Org, Design System');
		expect(body).toContain('T-A705');
		expect(body).toContain('External · Claude Code');
		expect(body).toContain('Connected to HQ');
		expect(body).toContain('Active · expires in 4 h');
		expect(body).not.toContain('/private/home/ada');
	});

	it('renders nothing when no card is active', () => {
		const { body } = render(RemoteMemberTooltip, {
			props: { organizationId: 'org-1', snapshot: SNAPSHOT }
		});
		expect(body).not.toContain('role="tooltip"');
	});
});

describe('RemoteTipController a11y, hover, keyboard focus, and Escape dismiss', () => {
	class FakeTrigger {
		isConnected = true;
		dataset: Record<string, string | undefined>;
		attrs = new Map<string, string>();
		constructor(memberId: string, attrs?: Record<string, string>) {
			this.dataset = { remoteTip: memberId };
			if (attrs) {
				for (const [k, v] of Object.entries(attrs)) this.attrs.set(k, v);
			}
		}
		closest(sel: string) {
			return sel === '[data-remote-tip]' && this.dataset.remoteTip ? this : null;
		}
		contains(node: unknown) {
			return node === this;
		}
		matches() {
			return false;
		}
		getAttribute(name: string) {
			return this.attrs.get(name) ?? null;
		}
		setAttribute(name: string, val: string) {
			this.attrs.set(name, val);
		}
		removeAttribute(name: string) {
			this.attrs.delete(name);
		}
	}

	type ListenerBucket = {
		capture: Set<(e: Event) => void>;
		bubble: Set<(e: Event) => void>;
	};
	let docListeners: Map<string, ListenerBucket>;
	let winListeners: Map<string, ListenerBucket>;

	beforeEach(() => {
		vi.useFakeTimers();
		docListeners = new Map();
		winListeners = new Map();
		const isCapture = (opts?: boolean | AddEventListenerOptions) =>
			typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
		const makeTarget = (map: Map<string, ListenerBucket>) => ({
			activeElement: null as unknown,
			addEventListener: (
				type: string,
				fn: (e: Event) => void,
				opts?: boolean | AddEventListenerOptions
			) => {
				const bucket = map.get(type) ?? { capture: new Set(), bubble: new Set() };
				(isCapture(opts) ? bucket.capture : bucket.bubble).add(fn);
				map.set(type, bucket);
			},
			removeEventListener: (
				type: string,
				fn: (e: Event) => void,
				opts?: boolean | AddEventListenerOptions
			) => {
				const bucket = map.get(type);
				if (bucket) (isCapture(opts) ? bucket.capture : bucket.bubble).delete(fn);
			}
		});
		(globalThis as { document?: unknown }).document = makeTarget(docListeners);
		(globalThis as { window?: unknown }).window = makeTarget(winListeners);
	});

	afterEach(() => {
		vi.useRealTimers();
		delete (globalThis as { document?: unknown }).document;
		delete (globalThis as { window?: unknown }).window;
	});

	const fireEvent = (type: string, event: Record<string, unknown>) => {
		let stopped = false;
		const prevStop = event.stopPropagation as (() => void) | undefined;
		const wrapped = {
			...event,
			preventDefault: (event.preventDefault as (() => void) | undefined) ?? vi.fn(),
			stopPropagation: () => {
				stopped = true;
				prevStop?.();
			}
		};
		const phases = [
			winListeners.get(type)?.capture,
			docListeners.get(type)?.capture,
			docListeners.get(type)?.bubble,
			winListeners.get(type)?.bubble
		];
		for (const listeners of phases) {
			if (!listeners) continue;
			for (const fn of [...listeners]) fn(wrapped as unknown as Event);
			if (stopped) break;
		}
		return wrapped;
	};

	const fireDoc = fireEvent;

	const makeMockTip = () => ({ contains: () => false }) as unknown as HTMLElement;

	it('opens on keyboard Tab + focusin, binds aria-describedby, and dismisses on capture-phase Escape before pre-registered Sheet/Dialog bubble listeners', () => {
		const trigger = new FakeTrigger('ada');
		let shownId: string | null = null;
		let tipEl: HTMLElement | null = null;

		// Simulate Bits UI <Sheet.Content> / <Dialog.Content> registering bubble-phase Escape on document BEFORE lazy tooltip mount.
		const sheetEscape = vi.fn();
		const onSheetKeydown = (e: Event) => {
			if ((e as KeyboardEvent).key === 'Escape') sheetEscape(e);
		};
		document.addEventListener('keydown', onSheetKeydown);

		const ctrl = new RemoteTipController({
			get tipElement() {
				return tipEl;
			},
			onShow: (anchor, id) => {
				shownId = id;
				tipEl = makeMockTip();
				setRemoteTipAria(anchor);
			},
			onHide: () => {
				shownId = null;
				tipEl = null;
			}
		});
		const detach = ctrl.attach();

		fireDoc('keydown', { key: 'Tab', stopPropagation: vi.fn() });
		fireDoc('focusin', { target: trigger });
		expect(shownId).toBe('ada');
		expect(trigger.getAttribute('aria-describedby')).toBe(REMOTE_TIP_ID);

		const preventDefault = vi.fn();
		const stopPropagation = vi.fn();
		fireDoc('keydown', { key: 'Escape', preventDefault, stopPropagation });
		expect(preventDefault).toHaveBeenCalledOnce();
		expect(stopPropagation).toHaveBeenCalledOnce();
		expect(sheetEscape).not.toHaveBeenCalled();
		expect(shownId).toBeNull();
		expect(trigger.getAttribute('aria-describedby')).toBeNull();

		// A second Escape now reaches the enclosing Sheet/Dialog listener.
		fireDoc('keydown', { key: 'Escape' });
		expect(sheetEscape).toHaveBeenCalledOnce();

		detach();
		document.removeEventListener('keydown', onSheetKeydown);
		// Verify capture-phase keydown listener was cleanly removed on detach.
		expect(winListeners.get('keydown')?.capture.size ?? 0).toBe(0);
	});

	it('opens after hover delay and hides after pointerout delay', () => {
		const trigger = new FakeTrigger('ada');
		let shownId: string | null = null;
		let tipEl: HTMLElement | null = null;
		const ctrl = new RemoteTipController({
			get tipElement() {
				return tipEl;
			},
			onShow: (anchor, id) => {
				shownId = id;
				tipEl = makeMockTip();
				setRemoteTipAria(anchor);
			},
			onHide: () => {
				shownId = null;
				tipEl = null;
			}
		});
		const detach = ctrl.attach();

		fireDoc('pointerover', { target: trigger });
		expect(shownId).toBeNull();
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(shownId).toBe('ada');
		expect(trigger.getAttribute('aria-describedby')).toBe(REMOTE_TIP_ID);

		fireDoc('pointerout', { target: trigger, relatedTarget: null });
		expect(shownId).toBe('ada');
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(shownId).toBeNull();
		expect(trigger.getAttribute('aria-describedby')).toBeNull();

		clearRemoteTipAria(trigger as unknown as HTMLElement);
		detach();
	});

	it('clears state on SPA route change without swallowing Escape or resurfacing a ghost tooltip', () => {
		const trigger = new FakeTrigger('ada');
		let shownId: string | null = null;
		let tipEl: HTMLElement | null = null;
		const ctrl = new RemoteTipController({
			get tipElement() {
				return tipEl;
			},
			onShow: (anchor, id) => {
				shownId = id;
				tipEl = makeMockTip();
				setRemoteTipAria(anchor);
			},
			onHide: () => {
				shownId = null;
				tipEl = null;
			}
		});
		const detach = ctrl.attach();

		fireDoc('keydown', { key: 'Tab', stopPropagation: vi.fn() });
		fireDoc('focusin', { target: trigger });
		expect(shownId).toBe('ada');
		expect(ctrl.activeAnchor).toBe(trigger);

		// Simulate SvelteKit SPA navigation (afterNavigate -> noteRouteChange).
		ctrl.noteRouteChange();
		expect(shownId).toBeNull();
		expect(ctrl.activeAnchor).toBeNull();
		expect(ctrl.activeMemberId).toBeNull();
		expect(ctrl.hadKeyboard).toBe(false);
		expect(trigger.getAttribute('aria-describedby')).toBeNull();

		// Escape on the new route must NOT be swallowed.
		const stopPropagation = vi.fn();
		fireDoc('keydown', { key: 'Escape', stopPropagation });
		expect(stopPropagation).not.toHaveBeenCalled();

		// Navigating back without new keyboard/hover interaction does not resurface the tooltip.
		fireDoc('focusin', { target: trigger });
		expect(shownId).toBeNull();

		detach();
	});

	it('clears stale controller state after live SSE revocation removes data-remote-tip and never swallows Escape when unmounted', () => {
		const trigger = new FakeTrigger('ada');
		let shownId: string | null = null;
		let tipEl: HTMLElement | null = null;
		const ctrl = new RemoteTipController({
			get tipElement() {
				return tipEl;
			},
			onShow: (anchor, id) => {
				shownId = id;
				tipEl = makeMockTip();
				setRemoteTipAria(anchor);
			},
			onHide: () => {
				shownId = null;
				tipEl = null;
			}
		});
		const detach = ctrl.attach();

		// Open via hover.
		fireDoc('pointerover', { target: trigger });
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(shownId).toBe('ada');

		// Simulate live SSE revocation: data-remote-tip removed and tooltip unmounted (tipElement === null).
		delete trigger.dataset.remoteTip;
		tipEl = null;

		// Pressing Escape while tooltip is unmounted clears stale state without swallowing Escape.
		const stopPropagation = vi.fn();
		fireDoc('keydown', { key: 'Escape', stopPropagation });
		expect(stopPropagation).not.toHaveBeenCalled();
		expect(ctrl.activeAnchor).toBeNull();
		expect(ctrl.activeMemberId).toBeNull();
		expect(shownId).toBeNull();

		// Re-grant and open again, then revoke and leave via pointerout without pressing Escape.
		trigger.dataset.remoteTip = 'ada';
		fireDoc('pointerover', { target: trigger });
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(shownId).toBe('ada');

		delete trigger.dataset.remoteTip;
		fireDoc('pointerout', { target: trigger, relatedTarget: null });
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(ctrl.activeAnchor).toBeNull();
		expect(shownId).toBeNull();

		// Re-open via keyboard, revoke (removing data-remote-tip), and blur via focusout.
		trigger.dataset.remoteTip = 'ada';
		fireDoc('keydown', { key: 'Tab', stopPropagation: vi.fn() });
		fireDoc('focusin', { target: trigger });
		expect(shownId).toBe('ada');

		delete trigger.dataset.remoteTip;
		fireDoc('focusout', { target: trigger, relatedTarget: null });
		expect(ctrl.activeAnchor).toBeNull();
		expect(shownId).toBeNull();

		detach();
	});

	it('ignores programmatic focusin on tabindex="-1" headings while still allowing hover', () => {
		const heading = new FakeTrigger('ada', { tabindex: '-1' });
		let shownId: string | null = null;
		const ctrl = new RemoteTipController({
			tipElement: null,
			onShow: (_anchor, id) => {
				shownId = id;
			},
			onHide: () => {
				shownId = null;
			}
		});
		const detach = ctrl.attach();

		// Simulate keyboard navigation opening a panel/page whose heading receives programmatic .focus().
		fireDoc('keydown', { key: 'Tab', stopPropagation: vi.fn() });
		fireDoc('focusin', { target: heading });
		expect(shownId).toBeNull();
		expect(ctrl.activeAnchor).toBeNull();

		// Hovering that same heading still opens the tooltip after the hover delay.
		fireDoc('pointerover', { target: heading });
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(shownId).toBe('ada');

		detach();
	});

	it('bootstrap ignores programmatic focusin on tabindex="-1" headings and resets keyboard state on route change', () => {
		const heading = new FakeTrigger('ada', { tabindex: '-1' });
		const link = new FakeTrigger('ada');
		const onActivate = vi.fn();
		const bootstrap = attachRemoteTipBootstrap(onActivate);

		fireDoc('keydown', { key: 'Tab' });
		fireDoc('focusin', { target: heading });
		expect(onActivate).not.toHaveBeenCalled();

		bootstrap.resetKeyboard();
		fireDoc('focusin', { target: link });
		expect(onActivate).not.toHaveBeenCalled();

		// Hover on the heading still activates the bootstrap lazily, while touch pointerover is ignored.
		fireDoc('pointerover', { target: heading, pointerType: 'touch' });
		expect(onActivate).not.toHaveBeenCalled();

		fireDoc('pointerover', { target: heading, pointerType: 'mouse' });
		expect(onActivate).toHaveBeenCalledWith({
			anchor: heading,
			memberId: 'ada',
			mode: 'pointer'
		});

		bootstrap.dispose();
	});

	it('ignores touch pointerover and cancels pending hover timers on fast pointerdown or scroll', () => {
		const trigger = new FakeTrigger('ada');
		let shownId: string | null = null;
		const ctrl = new RemoteTipController({
			tipElement: null,
			onShow: (_anchor, id) => {
				shownId = id;
			},
			onHide: () => {
				shownId = null;
			}
		});
		const detach = ctrl.attach();

		// Touch pointerover never schedules the hover tooltip.
		fireDoc('pointerover', { target: trigger, pointerType: 'touch' });
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(shownId).toBeNull();

		// Fast click (pointerdown) within the 120ms delay cancels the pending show timer.
		fireDoc('pointerover', { target: trigger, pointerType: 'mouse' });
		fireDoc('pointerdown', { target: trigger });
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(shownId).toBeNull();

		// Fast scroll within the 120ms delay cancels the pending show timer.
		fireDoc('pointerover', { target: trigger, pointerType: 'mouse' });
		fireDoc('scroll', {});
		vi.advanceTimersByTime(REMOTE_TIP_DELAY_MS);
		expect(shownId).toBeNull();

		detach();
	});
});
