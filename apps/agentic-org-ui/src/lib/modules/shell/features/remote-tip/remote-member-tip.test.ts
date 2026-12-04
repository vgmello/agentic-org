import { render } from 'svelte/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ExternalSessionSummary, OrgSnapshot } from '$lib/proto';
import RemoteMemberTooltip from './RemoteMemberTooltip.svelte';
import {
	buildRemoteMemberCardData,
	computeTooltipPosition,
	formatLeaseDetail
} from './remote-member-tip';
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
		{ id: 't-ui', name: 'UI', version: 1 },
		{ id: 't-core', name: 'Core Platform', lead_member_id: 'ada', version: 1 }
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
		constructor(memberId: string) {
			this.dataset = { remoteTip: memberId };
		}
		closest(sel: string) {
			return sel === '[data-remote-tip]' ? this : null;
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

	let docListeners: Map<string, Set<(e: Event) => void>>;
	let winListeners: Map<string, Set<(e: Event) => void>>;

	beforeEach(() => {
		vi.useFakeTimers();
		docListeners = new Map();
		winListeners = new Map();
		const makeTarget = (map: Map<string, Set<(e: Event) => void>>) => ({
			activeElement: null as unknown,
			addEventListener: (type: string, fn: (e: Event) => void) => {
				const set = map.get(type) ?? new Set();
				set.add(fn);
				map.set(type, set);
			},
			removeEventListener: (type: string, fn: (e: Event) => void) => {
				map.get(type)?.delete(fn);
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

	const fireDoc = (type: string, event: Record<string, unknown>) => {
		for (const fn of docListeners.get(type) ?? []) fn(event as unknown as Event);
	};

	it('opens on keyboard Tab + focusin, binds aria-describedby, and dismisses on Escape with stopPropagation', () => {
		const trigger = new FakeTrigger('ada');
		let shownId: string | null = null;
		const ctrl = new RemoteTipController({
			tipElement: null,
			onShow: (anchor, id) => {
				shownId = id;
				setRemoteTipAria(anchor);
			},
			onHide: () => {
				shownId = null;
			}
		});
		const detach = ctrl.attach();

		fireDoc('keydown', { key: 'Tab', stopPropagation: vi.fn() });
		fireDoc('focusin', { target: trigger });
		expect(shownId).toBe('ada');
		expect(trigger.getAttribute('aria-describedby')).toBe(REMOTE_TIP_ID);

		const stopPropagation = vi.fn();
		fireDoc('keydown', { key: 'Escape', stopPropagation });
		expect(stopPropagation).toHaveBeenCalledOnce();
		expect(shownId).toBeNull();
		expect(trigger.getAttribute('aria-describedby')).toBeNull();

		detach();
	});

	it('opens after hover delay and hides after pointerout delay', () => {
		const trigger = new FakeTrigger('ada');
		let shownId: string | null = null;
		const ctrl = new RemoteTipController({
			tipElement: null,
			onShow: (anchor, id) => {
				shownId = id;
				setRemoteTipAria(anchor);
			},
			onHide: () => {
				shownId = null;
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
});
