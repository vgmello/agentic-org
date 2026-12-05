import { afterEach, describe, expect, it, vi } from 'vitest';
import { buildHomeProjectHealthOverlays } from '$lib/modules/home/model';
import type { InboxItem } from '$lib/modules/inbox/types';
import type { ProjectRow } from '$lib/modules/projects/types';
import { deriveProjectHealth } from '$lib/platform/workspace/project-health';
import type { OfficeInfo, WorkItemSummary } from '$lib/proto';

const orgView = vi.fn();
const workSnapshot = vi.fn();
const inboxList = vi.fn();
const inboxSubscribe = vi.fn<(...args: unknown[]) => Promise<() => void>>(async () => () => {});

vi.mock('$lib/modules/organization/api', () => ({
	orgApi: {
		view: (...args: unknown[]) => orgView(...args)
	}
}));
vi.mock('$lib/modules/work/client', () => ({
	workApi: {
		snapshot: (...args: unknown[]) => workSnapshot(...args)
	}
}));
vi.mock('$lib/modules/inbox/api', () => ({
	inboxApi: {
		list: (...args: unknown[]) => inboxList(...args),
		subscribe: (...args: unknown[]) => inboxSubscribe(...args)
	}
}));

vi.mock('$lib/platform/auth/app-session.svelte', () => {
	let state: object = { kind: 'loading' };
	const listeners = new Set<(next: object) => void>();
	return {
		appSession: {
			get state() {
				return state;
			},
			sessionGeneration: 0,
			onStateChanged: (listener: (next: object) => void) => {
				listeners.add(listener);
				return () => listeners.delete(listener);
			},
			setState: (next: object) => {
				state = next;
				for (const listener of listeners) listener(next);
			}
		}
	};
});

import { shownPosition } from '$lib/modules/organization/live';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { ShellData } from './shell-data.svelte';

const baseOffices: OfficeInfo[] = [
	{
		id: 'office-1',
		organization_id: 'org-1',
		name: 'HQ',
		role: 'hq',
		host: 'This computer',
		status: 'active'
	}
];

afterEach(() => {
	vi.clearAllMocks();
});

describe('ShellData inboxLoadedOrganizationId', () => {
	it('stays undefined when inboxApi.list rejects, sets on fulfillment, and clears on reset and dispose', async () => {
		orgView.mockResolvedValue({ snapshot: { members: [], teams: [], projects: [] } });
		workSnapshot.mockResolvedValue({ items: [] });
		inboxList.mockRejectedValueOnce(new Error('Inbox unavailable'));

		let currentOrg = 'org-1';
		const shell = new ShellData({
			getOrganizationId: () => currentOrg,
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices) => offices
		});

		const rejectedResult = await shell.load('org-1', true).promise;
		expect(rejectedResult).toEqual({ inboxUpdated: false, workUpdated: true });
		expect(shell.loaded).toBe(true);
		expect(shell.loadedOrganizationId).toBe('org-1');
		expect(shell.inboxLoadedOrganizationId).toBeUndefined();

		const inboxRows = [{ id: 'inbox-1', state: 'open' }] as unknown as InboxItem[];
		inboxList.mockResolvedValueOnce(inboxRows);
		const fulfilledResult = await shell.refresh();
		expect(fulfilledResult).toEqual({ inboxUpdated: true, workUpdated: true });
		expect(shell.inboxLoadedOrganizationId).toBe('org-1');
		expect(shell.inboxItems).toEqual(inboxRows);

		currentOrg = 'org-2';
		inboxList.mockRejectedValueOnce(new Error('Org 2 inbox unavailable'));
		const switchedResult = await shell.load('org-2', true).promise;
		expect(switchedResult).toEqual({ inboxUpdated: false, workUpdated: true });
		expect(shell.loadedOrganizationId).toBe('org-2');
		expect(shell.inboxLoadedOrganizationId).toBeUndefined();

		inboxList.mockResolvedValueOnce([]);
		await shell.refresh();
		expect(shell.inboxLoadedOrganizationId).toBe('org-2');

		shell.dispose();
		expect(shell.inboxLoadedOrganizationId).toBeUndefined();
	});

	it('withdraws owner Inbox records immediately and fences already-started shell hydrations', async () => {
		orgView.mockResolvedValue({ snapshot: { members: [], teams: [], projects: [] } });
		workSnapshot.mockResolvedValue({ items: [] });
		const ownerItem = {
			id: 'hq:review:r1',
			state: 'open',
			fromOpenInbox: true,
			attachments: [{ filename: 'owner-plan.png' }]
		} as unknown as InboxItem;
		const independent = { id: 'external:auth:a1', state: 'open' } as InboxItem;
		inboxList.mockResolvedValueOnce([ownerItem, independent]);

		const shell = new ShellData({
			getOrganizationId: () => 'org-1',
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices) => offices
		});
		await shell.load('org-1', true).promise;
		expect(shell.inboxItems).toEqual([ownerItem, independent]);

		const refused = Promise.withResolvers<InboxItem[]>();
		const pending = Promise.withResolvers<InboxItem[]>();
		let reportRefusal: (() => void) | undefined;
		inboxList.mockImplementationOnce((_id, _signal, onOpenInbox) => {
			reportRefusal = () => onOpenInbox?.({ references: [], denied: true });
			return refused.promise;
		});
		inboxList.mockReturnValueOnce(pending.promise);
		const older = shell.refresh();
		const newer = shell.refresh();
		reportRefusal?.();
		expect(shell.inboxItems).toEqual([independent]);

		const refreshed = { ...independent, title: 'Updated authorized approval' };
		pending.resolve([ownerItem, refreshed]);
		await newer;
		expect(shell.inboxItems).toEqual([refreshed]);
		refused.reject(new Error('Owner Inbox access revoked'));
		await older;

		inboxList.mockResolvedValueOnce([ownerItem, refreshed]);
		await shell.refresh();
		expect(shell.inboxItems).toEqual([ownerItem, refreshed]);
	});

	it('forwards AbortSignal to all 4 shell loaders and aborts superseded or cancelled loads', async () => {
		const orgSignals: (AbortSignal | undefined)[] = [];
		const workSignals: (AbortSignal | undefined)[] = [];
		const inboxSignals: (AbortSignal | undefined)[] = [];
		const officeSignals: (AbortSignal | undefined)[] = [];

		orgView.mockImplementation((_id: string, signal?: AbortSignal) => {
			orgSignals.push(signal);
			return Promise.resolve({ snapshot: { members: [], teams: [], projects: [] } });
		});
		workSnapshot.mockImplementation(
			(_id: string, _p?: string, _c?: string, signal?: AbortSignal) => {
				workSignals.push(signal);
				return Promise.resolve({ items: [] });
			}
		);
		inboxList.mockImplementation((_id: string, signal?: AbortSignal) => {
			inboxSignals.push(signal);
			return Promise.resolve([]);
		});

		const shell = new ShellData({
			getOrganizationId: () => 'org-1',
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices, signal) => {
				officeSignals.push(signal);
				return offices;
			}
		});

		const first = shell.load('org-1', true);
		await Promise.resolve();
		expect(orgSignals[0]?.aborted).toBe(false);
		expect(workSignals[0]?.aborted).toBe(false);
		expect(inboxSignals[0]?.aborted).toBe(false);
		expect(officeSignals[0]?.aborted).toBe(false);

		const second = shell.load('org-1', false);
		await Promise.resolve();
		expect(orgSignals[0]?.aborted).toBe(true);
		expect(workSignals[0]?.aborted).toBe(true);
		expect(inboxSignals[0]?.aborted).toBe(true);
		expect(officeSignals[0]?.aborted).toBe(true);
		expect(orgSignals[1]?.aborted).toBe(false);

		await Promise.all([first.promise, second.promise]);

		const third = shell.load('org-1', false);
		third.cancel();
		expect(orgSignals[2]?.aborted).toBe(true);
		await third.promise;
	});

	it('stores frozen projectHealthById overlays, filters stale team IDs, ignores wrong org/post-dispose, and clears on reset', async () => {
		orgView.mockResolvedValue({
			snapshot: {
				members: [],
				teams: [{ id: 'team-1', slug: 'platform', name: 'Platform', version: 1 }],
				projects: [{ id: 'p-1', name: 'Federation' }],
				project_teams: [
					{ id: 'pt-valid', project_id: 'p-1', team_id: 'team-1', version: 1 },
					{ id: 'pt-stale', project_id: 'p-1', team_id: 'team-deleted', version: 1 }
				]
			}
		});
		workSnapshot.mockResolvedValue({ items: [] });
		inboxList.mockResolvedValue([]);

		let currentOrg = 'org-1';
		const shell = new ShellData({
			getOrganizationId: () => currentOrg,
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices) => offices
		});

		await shell.load('org-1', true).promise;

		// validProjectTeams strips dangling project_teams entries not present in snapshot.teams.
		expect(shell.validProjectTeams).toEqual([
			{ id: 'pt-valid', project_id: 'p-1', team_id: 'team-1', version: 1 }
		]);

		// Wrong organization updates are ignored.
		shell.setProjectHealthOverlays('org-other', {
			'p-1': { dueDate: '2026-11-20', blockedCount: 2, teamIds: ['team-1'] }
		});
		expect(shell.projectHealthById).toEqual({});

		// Active org overlays are frozen and stale teamIds are filtered against snapshot.teams.
		shell.setProjectHealthOverlays('org-1', {
			'p-1': {
				dueDate: '2026-11-20',
				blockedCount: 1,
				criticalBugCount: 2,
				teamIds: ['team-1', 'team-deleted']
			}
		});
		expect(Object.isFrozen(shell.projectHealthById)).toBe(true);
		expect(Object.isFrozen(shell.projectHealthById['p-1'])).toBe(true);
		expect(shell.projectHealthById['p-1']).toEqual({
			dueDate: '2026-11-20',
			blockedCount: 1,
			criticalBugCount: 2,
			teamIds: ['team-1']
		});

		// Switching org with reset=true clears stale overlays.
		currentOrg = 'org-2';
		await shell.load('org-2', true).promise;
		expect(shell.projectHealthById).toEqual({});

		// Updates after dispose() are ignored.
		shell.dispose();
		shell.setProjectHealthOverlays('org-2', { 'p-1': { dueDate: '2026-12-01' } });
		expect(shell.projectHealthById).toEqual({});
	});

	it('clears volatile Home counts on live refresh and on leaving Home while preserving dueDate and teamIds (N2)', async () => {
		const nowMs = Date.parse('2026-11-27T12:00:00Z');
		orgView.mockResolvedValue({
			snapshot: {
				members: [],
				teams: [{ id: 'team-1', slug: 'platform', name: 'Platform', version: 1 }],
				projects: [{ id: 'p-1', name: 'Federation' }],
				project_teams: []
			}
		});
		inboxList.mockResolvedValue([]);
		workSnapshot.mockResolvedValueOnce({ items: [] });

		const shell = new ShellData({
			getOrganizationId: () => 'org-1',
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices) => offices
		});
		await shell.load('org-1', true).promise;

		// Home publishes volatile counts + dueDate + teamIds -> sidebar reflects Off track.
		shell.setProjectHealthOverlays('org-1', {
			'p-1': {
				dueDate: '2026-11-20',
				doneCount: 1,
				totalCount: 2,
				blockedCount: 1,
				criticalBugCount: 1,
				teamIds: ['team-1']
			}
		});
		expect(
			deriveProjectHealth({
				projectId: 'p-1',
				workItems: shell.workItems,
				inboxItems: shell.inboxItems,
				projectTeams: shell.validProjectTeams,
				overlay: shell.projectHealthById['p-1'],
				nowMs
			}).tone
		).toBe('bad');

		// Live refresh lands with all work completed & 0 blockers/bugs -> volatile counts stripped,
		// dueDate + teamIds preserved, sidebar immediately transitions to On track!
		const doneTask: WorkItemSummary = {
			id: 'w-1',
			kind: 'task',
			project_id: 'p-1',
			short_id: 'ORG-1',
			title: 'Finished task',
			status: 'done',
			created_by: 'owner',
			created_at: '2026-11-20T10:00:00Z',
			updated_at: '2026-11-27T10:00:00Z',
			severity_confirmed: false,
			reopen_count: 0,
			fixes: [],
			fixed_by: [],
			checklist: { total: 0, done: 0, required_left: 0 },
			done_anyway: false,
			owner_office_id: 'office-1',
			generation: 1,
			version: 1,
			deleted: false
		};
		workSnapshot.mockResolvedValueOnce({ items: [doneTask] });
		await shell.refresh();

		expect(shell.projectHealthById['p-1']).toEqual({
			dueDate: '2026-11-20',
			teamIds: ['team-1']
		});
		expect(
			deriveProjectHealth({
				projectId: 'p-1',
				workItems: shell.workItems,
				inboxItems: shell.inboxItems,
				projectTeams: shell.validProjectTeams,
				overlay: shell.projectHealthById['p-1'],
				nowMs
			})
		).toEqual({ tone: 'ok', label: 'On track', statusPillClass: 't-green' });

		// Leaving Home (clearVolatileProjectHealthCounts) also clears volatile counts immediately while keeping dueDate & teamIds.
		shell.setProjectHealthOverlays('org-1', {
			'p-1': {
				dueDate: '2026-11-20',
				doneCount: 0,
				totalCount: 2,
				blockedCount: 2,
				teamIds: ['team-1']
			}
		});
		shell.clearVolatileProjectHealthCounts('org-1');
		expect(shell.projectHealthById['p-1']).toEqual({
			dueDate: '2026-11-20',
			teamIds: ['team-1']
		});

		// Preserving dueDate on failed homeApi.projects retains dueDate without losing it.
		shell.setProjectHealthOverlays(
			'org-1',
			{ 'p-1': { teamIds: ['team-1'] } },
			{ preserveDueDate: true }
		);
		expect(shell.projectHealthById['p-1']).toEqual({
			dueDate: '2026-11-20',
			teamIds: ['team-1']
		});
		shell.dispose();
	});

	it('preserves Home overlays published while shell.load() is in flight, strips on subsequent refresh, and guards wrong-org/post-dispose clears (M1, L2)', async () => {
		const nowMs = Date.parse('2026-11-27T12:00:00Z');
		orgView.mockResolvedValue({
			snapshot: {
				members: [],
				teams: [{ id: 'team-1', slug: 'platform', name: 'Platform', version: 1 }],
				projects: [
					{ id: 'p-bug', name: 'Office federation' },
					{ id: 'p-stale-team', name: 'Unassigned project' }
				],
				project_teams: []
			}
		});
		inboxList.mockResolvedValue([]);

		let resolveInitialWork!: (v: { items: WorkItemSummary[] }) => void;
		workSnapshot.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					resolveInitialWork = resolve;
				})
		);

		const shell = new ShellData({
			getOrganizationId: () => 'org-1',
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices) => offices
		});

		// Start initial shell.load (seq=1); Home finishes publishing BEFORE shell.load settles.
		const initialLoad = shell.load('org-1', true);
		await Promise.resolve();
		const rows = makeParityRows();
		const homeProjects = [
			{
				id: 'p-bug',
				name: 'Office federation',
				done: 1,
				total: 2,
				open: 1,
				blocked: 0,
				members: 2,
				due: '2026-11-20'
			}
		];
		shell.setProjectHealthOverlays('org-1', buildHomeProjectHealthOverlays(rows, homeProjects));

		// Initial shell.load (seq=1) now settles -> MUST NOT wipe Home's in-flight volatile counts.
		resolveInitialWork({ items: [] });
		await initialLoad.promise;

		expect(shell.projectHealthById['p-bug']).toEqual({
			dueDate: '2026-11-20',
			doneCount: 1,
			totalCount: 2,
			criticalBugCount: 1,
			teamIds: ['team-1']
		});
		const sidebarHealth = (projectId: string) =>
			deriveProjectHealth({
				projectId,
				workItems: shell.workItems,
				inboxItems: shell.inboxItems,
				projectTeams: shell.validProjectTeams,
				overlay: shell.projectHealthById[projectId],
				nowMs
			});
		expect(sidebarHealth('p-bug')).toEqual({
			tone: 'bad',
			label: 'Off track',
			statusPillClass: 't-red'
		});
		expect(sidebarHealth('p-stale-team')).toEqual({
			tone: 'warn',
			label: 'At risk',
			statusPillClass: 't-amber'
		});

		// Wrong-org clearVolatileProjectHealthCounts is safely ignored.
		shell.clearVolatileProjectHealthCounts('org-other');
		expect(shell.projectHealthById['p-bug']?.criticalBugCount).toBe(1);

		// A subsequent shell.refresh() (seq=2 > 1) strips volatile counts and reflects live workItems.
		workSnapshot.mockResolvedValueOnce({ items: [] });
		await shell.refresh();
		expect(shell.projectHealthById['p-bug']).toEqual({
			dueDate: '2026-11-20',
			teamIds: ['team-1']
		});
		expect(sidebarHealth('p-bug')).toEqual({
			tone: 'ok',
			label: 'On track',
			statusPillClass: 't-green'
		});

		// Post-dispose clearVolatileProjectHealthCounts is safely ignored.
		shell.setProjectHealthOverlays('org-1', {
			'p-bug': { dueDate: '2026-11-20', blockedCount: 2 }
		});
		shell.dispose();
		shell.clearVolatileProjectHealthCounts('org-1');
		expect(shell.projectHealthById['p-bug']?.blockedCount).toBe(2);
	});
});

function makeParityRows(): ProjectRow[] {
	return [
		{
			id: 'p-bug',
			number: 1,
			slug: 'office-federation',
			name: 'Office federation',
			ownerTeam: { id: 'team-1', name: 'Platform', ref: 'TEAM-1' },
			contributors: [],
			archived: false,
			tasks: { todo: 1, inProgress: 0, blocked: 0, done: 1, cancelled: 0 },
			bugs: { critical: 1, major: 0, minor: 0, trivial: 0, unset: 0 },
			developmentProcess: null
		},
		{
			id: 'p-stale-team',
			number: 2,
			slug: 'unassigned',
			name: 'Unassigned project',
			ownerTeam: { id: 'team-deleted', name: 'Ghost', ref: 'TEAM-9' },
			contributors: [],
			archived: false,
			tasks: { todo: 0, inProgress: 0, blocked: 0, done: 0, cancelled: 0 },
			bugs: { critical: 0, major: 0, minor: 0, trivial: 0, unset: 0 },
			developmentProcess: null
		}
	];
}

describe('ShellData Inbox subscription', () => {
	const shellFor = (getOrg: () => string) =>
		new ShellData({
			getOrganizationId: getOrg,
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices) => offices
		});
	const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

	it('opens once after the first applied load, from the earlier of the org view and the Inbox read', async () => {
		const view = { epoch: 3, seq: 10 };
		orgView.mockResolvedValue({
			snapshot: { members: [], teams: [], projects: [], position: view }
		});
		workSnapshot.mockResolvedValue({ items: [] });
		const messaging = { incarnation: 'boot-1', seq: 4 };
		inboxList.mockImplementation(async (...args: unknown[]) => {
			(args[4] as (p: unknown) => void)({ org: { epoch: 3, seq: 12 }, messaging });
			return [];
		});
		const stop = vi.fn();
		inboxSubscribe.mockResolvedValueOnce(stop);
		const shell = shellFor(() => 'org-1');

		const superseded = shell.load('org-1', true);
		await shell.load('org-1').promise;
		await superseded.promise;
		await shell.refresh();
		expect(inboxSubscribe).toHaveBeenCalledOnce();
		expect(inboxSubscribe.mock.calls[0].slice(0, 2)).toEqual(['org-1', { org: view, messaging }]);
		expect(shownPosition('org-1')).toEqual(view);

		const onChange = inboxSubscribe.mock.calls[0][2] as () => void;
		orgView.mockClear();
		workSnapshot.mockClear();
		inboxList.mockClear();
		onChange();
		await flush();
		expect(inboxList).toHaveBeenCalledOnce();
		expect(orgView).not.toHaveBeenCalled();
		expect(workSnapshot).not.toHaveBeenCalled();
		shell.dispose();
		expect(stop).toHaveBeenCalledOnce();
	});

	it('scopes live inbox.changed refreshes exclusively to inboxApi.list while preserving OpenInboxFence and AbortSignal', async () => {
		const loadOffices = vi.fn(async (_id: string, offices: OfficeInfo[]) => offices);
		orgView.mockResolvedValue({ snapshot: { members: [], teams: [], projects: [] } });
		workSnapshot.mockResolvedValue({ items: [] });
		const openItem = { id: 'hq:ask:1', state: 'open', fromOpenInbox: true } as unknown as InboxItem;
		const keptItem = { id: 'ext:auth:1', state: 'open' } as InboxItem;
		inboxList.mockResolvedValueOnce([openItem, keptItem]);
		const stop = vi.fn();
		inboxSubscribe.mockResolvedValueOnce(stop);

		const shell = new ShellData({
			getOrganizationId: () => 'org-1',
			getBaseOffices: () => baseOffices,
			loadOffices
		});
		await shell.load('org-1', true).promise;
		expect(shell.inboxItems).toEqual([openItem, keptItem]);

		const onChange = inboxSubscribe.mock.calls[0][2] as () => void;
		orgView.mockClear();
		workSnapshot.mockClear();
		loadOffices.mockClear();
		inboxList.mockClear();

		const firstSignalRef: { signal?: AbortSignal } = {};
		const firstPending = Promise.withResolvers<InboxItem[]>();
		let triggerDenial: (() => void) | undefined;
		inboxList.mockImplementationOnce((_id, signal, onOpenInbox) => {
			firstSignalRef.signal = signal as AbortSignal;
			triggerDenial = () => onOpenInbox?.({ references: [], denied: true });
			return firstPending.promise;
		});
		const updated = { id: 'ext:auth:2', state: 'open' } as InboxItem;
		inboxList.mockResolvedValueOnce([openItem, updated]);

		onChange();
		expect(firstSignalRef.signal?.aborted).toBe(false);
		onChange();
		expect(firstSignalRef.signal?.aborted).toBe(true);
		triggerDenial?.();
		expect(shell.inboxItems).toEqual([keptItem]);

		await flush();
		expect(shell.inboxItems).toEqual([updated]);
		expect(orgView).not.toHaveBeenCalled();
		expect(workSnapshot).not.toHaveBeenCalled();
		expect(loadOffices).not.toHaveBeenCalled();

		firstPending.resolve([openItem, keptItem]);
		await flush();
		expect(shell.inboxItems).toEqual([updated]);
		shell.dispose();
	});

	it('opens cursorless when the Inbox read fails and reopens for another organization', async () => {
		let org = 'org-1';
		orgView.mockResolvedValue({ snapshot: { members: [], teams: [], projects: [] } });
		workSnapshot.mockResolvedValue({ items: [] });
		inboxList.mockRejectedValueOnce(new Error('down')).mockResolvedValue([]);
		const stop = vi.fn();
		inboxSubscribe.mockResolvedValueOnce(stop);
		const shell = shellFor(() => org);

		await shell.load('org-1', true).promise;
		await flush();
		expect(inboxSubscribe.mock.calls[0].slice(0, 2)).toEqual(['org-1', undefined]);
		org = 'org-2';
		await shell.load('org-2', true).promise;
		expect(stop).toHaveBeenCalledOnce();
		expect(inboxSubscribe.mock.calls[1][0]).toBe('org-2');
		shell.dispose();
	});
});

describe('ShellData session change', () => {
	const setState = (state: object) =>
		(appSession as unknown as { setState: (s: object) => void }).setState(state);
	const settle = async () => {
		await new Promise((resolve) => setTimeout(resolve, 0));
	};
	const reads = () => inboxList.mock.calls.filter(([id]) => id === 'org-reauth').length;
	const opens = () => inboxSubscribe.mock.calls.filter(([id]) => id === 'org-reauth').length;

	it('repeated reauth publishes for one session neither refresh nor reopen', async () => {
		orgView.mockResolvedValue({ snapshot: { members: [], teams: [], projects: [] } });
		workSnapshot.mockResolvedValue({ items: [] });
		inboxList.mockResolvedValue([]);
		const session = {};
		setState({ kind: 'signed-in', session });
		await settle();
		const shell = new ShellData({
			getOrganizationId: () => 'org-reauth',
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices) => offices
		});
		await shell.load('org-reauth', true).promise;
		await settle();
		const before = [reads(), opens()];
		setState({ kind: 'signed-in', session, reauth: 'session_ended' });
		await settle();
		setState({ kind: 'signed-in', session, reauth: 'session_ended' });
		await settle();
		expect([reads(), opens()]).toEqual(before);
		shell.dispose();
	});

	it('a new session for the same organization closes the old stream, reloads and reopens', async () => {
		orgView.mockResolvedValue({ snapshot: { members: [], teams: [], projects: [] } });
		workSnapshot.mockResolvedValue({ items: [] });
		inboxList.mockResolvedValue([]);
		const stop = vi.fn();
		inboxSubscribe.mockResolvedValueOnce(stop);
		setState({ kind: 'signed-in', session: {} });
		await settle();
		const shell = new ShellData({
			getOrganizationId: () => 'org-reauth',
			getBaseOffices: () => baseOffices,
			loadOffices: async (_id, offices) => offices
		});
		await shell.load('org-reauth', true).promise;
		await settle();
		const before = [reads(), opens()];

		setState({ kind: 'signed-in', session: {} });
		await settle();
		expect(stop).toHaveBeenCalledOnce();
		expect([reads(), opens()]).toEqual([before[0] + 1, before[1] + 1]);
		shell.dispose();
		setState({ kind: 'loading' });
		setState({ kind: 'loading' });
	});
});
