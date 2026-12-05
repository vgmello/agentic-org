import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import InboxDetailDecisionActions from './InboxDetailDecisionActions.svelte';
import InboxDetailRequestFields from './InboxDetailRequestFields.svelte';
import DecisionSpotlight from '$lib/modules/home/features/DecisionSpotlight.svelte';
import type { OrgSnapshot, WorkItemSummary } from '$lib/proto';
import type { InboxItem } from '../../types';
import {
	deriveTriageItems,
	filterTriageItems,
	flattenGroups,
	groupTriageItems,
	highlightSegments,
	isDeniedOutcome,
	isOverflowTab,
	neighborCandidatesAfterResolve,
	nextSelectionAfterResolve,
	openWaitingCount,
	OVERFLOW_TABS,
	parseInboxCommentsJson,
	parseTriageTab,
	PRIMARY_TABS,
	queueSummaryLabel,
	sanitizeOpenHref,
	splitHref,
	triageScopeOptions,
	triageTabCounts
} from './triage-model';

const NOW = Date.parse('2026-11-23T12:00:00Z');
const minsAgo = (m: number) => new Date(NOW - m * 60_000).toISOString();
const minsAhead = (m: number) => new Date(NOW + m * 60_000).toISOString();

const SNAPSHOT: OrgSnapshot = {
	position: { epoch: 1, seq: 10 },
	teams: [
		{ id: 'platform', name: 'Platform', slug: 'platform', version: 1 },
		{ id: 'app', name: 'App', slug: 'app', version: 1 }
	],
	members: [
		{ id: 'owner', name: 'You', kind: 'person', owner: true, version: 1 },
		{
			id: 'ada',
			name: 'Ada',
			kind: 'agent',
			agent: {
				status: 'active',
				role: 'engineering_manager',
				title: 'Engineering Manager',
				messaging_name: 'ada',
				runtime: 'claude_code'
			},
			version: 1
		},
		{ id: 'maya', name: 'Maya Chen', kind: 'person', version: 1 }
	],
	projects: [
		{ id: 'v1', name: 'Agentic Org v1.0', key: 'v1.0', version: 1 },
		{ id: 'fed', name: 'Office federation', key: 'v0.9', version: 1 }
	],
	project_teams: [],
	areas: [
		{
			id: 'v1-gen',
			project_id: 'v1',
			name: 'General',
			general: true,
			team_id: 'platform',
			version: 1
		}
	]
};

const INBOX_ITEMS: InboxItem[] = [
	{
		id: 'in-urgent',
		kind: 'approval',
		source: 'Release sign-off',
		title: "Approve publishing Kai's sync update to v1.0",
		who: { id: 'ada', name: 'Ada', kind: 'agent' },
		team: { id: 'platform', name: 'Platform' },
		project: { id: 'v1', name: 'Agentic Org v1.0' },
		why: 'All 412 checks passed.',
		recommendation: 'Approve — review completed with zero open issues.',
		created_at: minsAgo(15),
		expires_at: minsAhead(180),
		actions: ['approve', 'deny'],
		open: { path: '/work/T-121', label: 'Open T-121' },
		state: 'open'
	},
	{
		id: 'in-today',
		kind: 'decision',
		source: 'Direction needed',
		title: 'Choose timed access or fixed lock',
		who: { id: 'maya', name: 'Maya Chen', kind: 'person' },
		team: { id: 'platform', name: 'Platform' },
		project: { id: 'fed', name: 'Office federation' },
		why: 'Offices edit shared manifests concurrently.',
		recommendation: 'Timed access reduces contention.',
		created_at: minsAgo(45),
		actions: ['choose'],
		choices: [
			{ id: 'timed', label: 'Use timed access' },
			{ id: 'fixed', label: 'Fixed lock' }
		],
		open: { path: '/work/T-118', label: 'Open T-118' },
		state: 'open'
	},
	{
		id: 'in-earlier',
		kind: 'question',
		source: 'Task question',
		title: 'Keep basket in server storage?',
		who: { id: 'ada', name: 'Ada', kind: 'agent' },
		team: { id: 'app', name: 'App' },
		project: { id: 'v1', name: 'Agentic Org v1.0' },
		why: 'Cross-device persistence.',
		created_at: minsAgo(36 * 60),
		actions: ['reply'],
		state: 'open'
	},
	{
		id: 'in-problem',
		kind: 'problem',
		source: 'Run crashed',
		title: 'Sync runner crashed on T-19',
		who: { id: 'ada', name: 'Ada', kind: 'agent' },
		team: { id: 'platform', name: 'Platform' },
		project: { id: 'fed', name: 'Office federation' },
		why: 'Permission denied on changelog.',
		created_at: minsAgo(90),
		actions: ['dismiss'],
		state: 'open'
	},
	{
		id: 'in-handled',
		kind: 'approval',
		source: 'Run approval',
		title: 'Approve the A-OC1 pins',
		who: { id: 'ada', name: 'Ada', kind: 'agent' },
		team: { id: 'platform', name: 'Platform' },
		project: { id: 'fed', name: 'Office federation' },
		why: 'Pins office contract versions.',
		created_at: minsAgo(48 * 60),
		actions: [],
		state: 'handled',
		handled: { outcome: 'Approved', by: 'you', at: minsAgo(120) }
	}
];

const WORK_ITEMS: WorkItemSummary[] = [
	{
		id: 'w-t121',
		short_id: 'T-121',
		kind: 'task',
		number: 121,
		title: 'Split codec 2a.3.2b',
		status: 'in_progress',
		project_id: 'v1',
		area_id: 'v1-gen',
		assignee_id: 'ada',
		created_by: 'ada',
		created_at: minsAgo(200),
		updated_at: minsAgo(10),
		severity_confirmed: false,
		fixes: [],
		fixed_by: [],
		checklist: { total: 3, done: 3, required_left: 0 },
		done_anyway: false,
		owner_office_id: 'office-hq',
		generation: 1,
		reopen_count: 0,
		version: 1,
		deleted: false
	},
	{
		id: 'w-req1',
		short_id: 'R-9',
		kind: 'request',
		number: 9,
		title: 'Scope audit log export',
		status: 'scoped',
		project_id: 'v1',
		area_id: 'v1-gen',
		assignee_id: 'maya',
		created_by: 'maya',
		created_at: minsAgo(100),
		updated_at: minsAgo(30),
		severity_confirmed: false,
		fixes: [],
		fixed_by: [],
		checklist: { total: 0, done: 0, required_left: 0 },
		done_anyway: false,
		owner_office_id: 'office-hq',
		generation: 1,
		reopen_count: 0,
		version: 1,
		deleted: false
	}
];

describe('highlightSegments', () => {
	it('returns single non-matching segment when query is blank', () => {
		expect(highlightSegments('Approve v1.0', '   ')).toEqual([
			{ text: 'Approve v1.0', match: false }
		]);
	});

	it('splits case-insensitively and escapes regex metacharacters safely', () => {
		expect(highlightSegments('Release (v1.0) & [v1.0] check', '(v1.0)')).toEqual([
			{ text: 'Release ', match: false },
			{ text: '(v1.0)', match: true },
			{ text: ' & [v1.0] check', match: false }
		]);
		expect(highlightSegments('Sync sync SYNC', 'sync')).toEqual([
			{ text: 'Sync', match: true },
			{ text: ' ', match: false },
			{ text: 'sync', match: true },
			{ text: ' ', match: false },
			{ text: 'SYNC', match: true }
		]);
	});
});

describe('triage model derivation, filtering, grouping and neighbour selection', () => {
	it('renders structured approval questions and Dismiss together after the reply cutoff', () => {
		const [item] = deriveTriageItems(
			[],
			SNAPSHOT,
			'owner',
			[
				{
					...INBOX_ITEMS[0],
					title: 'Choose deployment scope',
					actions: ['answer', 'dismiss'],
					questions: [
						{
							id: 'scope',
							question_type: 'choice',
							prompt: 'Which scope?',
							options: [
								{ id: 'staging', label: 'Staging' },
								{ id: 'production', label: 'Production' }
							]
						},
						{ id: 'reason', question_type: 'free_text', prompt: 'Why?' }
					],
					expires_at: minsAgo(60),
					snoozeable: false
				}
			],
			NOW
		);
		const noop = () => {};
		const { body } = render(InboxDetailDecisionActions, {
			props: {
				item,
				isBusy: false,
				controlsDisabled: false,
				shortcutsEnabled: false,
				isDenying: false,
				declineReason: '',
				replyText: '',
				zone: 'UTC',
				nowMs: NOW,
				isAskReplyCutoff: true,
				onDeclineReasonChange: noop,
				onReplyTextChange: noop,
				onPrimaryAction: noop,
				onSecondaryAction: noop,
				onArmDeny: noop,
				onCancelDeny: noop,
				onInboxRequest: noop,
				onDefer: noop,
				onOpenCustomSnooze: noop,
				onUnsnooze: noop
			}
		});
		expect(body).toContain('Which scope?');
		expect(body).toContain('Production');
		expect(body).toContain('Why?');
		expect(body).toContain('Send answers');
		expect(body).toContain('>Dismiss</button>');
		expect(body).not.toContain('>Approve</span>');
	});
	it('presents decision defaults neutrally using the human-readable choice label', () => {
		const decision = { ...INBOX_ITEMS[1], recommendation: 'timed' };
		const [triage] = deriveTriageItems([], SNAPSHOT, 'owner', [decision], NOW);
		expect(triage.recommendation).toBe('Use timed access');
		expect(triage.decision?.recommendation).toBe('Use timed access');
		expect(triage.recommendationTone).toBe('neutral');
	});
	const allItems = deriveTriageItems(WORK_ITEMS, SNAPSHOT, 'owner', INBOX_ITEMS, NOW);

	it('derives both open inbox/work decisions and handled inbox items with enriched metadata', () => {
		expect(openWaitingCount(allItems)).toBe(5);
		const urgent = allItems.find((i) => i.id === 'in-urgent');
		expect(urgent?.workRef).toBe('T-121');
		expect(urgent?.workRefDisplay).toBe('T-121 · Split codec 2a.3.2b');
		expect(urgent?.actorRole).toBe('Engineering Manager · Agent');
		expect(urgent?.isAgent).toBe(true);

		const handled = allItems.find((i) => i.id === 'in-handled');
		expect(handled?.state).toBe('handled');
		expect(handled?.handled?.outcome).toBe('Approved');
		expect(handled?.handled?.by).toBe('you');

		// Work-backed items derive createdAgeLabel from created_at rather than updated_at
		const agedWork = {
			...WORK_ITEMS[1],
			id: 'w-aged-req',
			short_id: 'R-99',
			title: 'Aged scoped request',
			created_at: new Date(NOW - 3 * 24 * 3_600_000).toISOString(),
			updated_at: new Date(NOW - 10 * 60_000).toISOString()
		};
		const derivedAged = deriveTriageItems([agedWork], SNAPSHOT, 'owner', [], NOW);
		expect(derivedAged[0]?.createdAgeLabel).toBe('3d ago');
		expect(derivedAged[0]?.ageLabel).toBe('10m ago');
	});

	it('computes accurate tab counts under scope filters', () => {
		expect(triageTabCounts(allItems)).toEqual({
			all: 5,
			approvals: 1,
			decisions: 1,
			questions: 1,
			snoozed: 0,
			handled: 1,
			problems: 1,
			work: 1
		});
		expect(triageTabCounts(allItems, { project: 'fed' })).toEqual({
			all: 2,
			approvals: 0,
			decisions: 1,
			questions: 0,
			snoozed: 0,
			handled: 1,
			problems: 1,
			work: 0
		});
	});

	it('filters by tab, urgency, scope, and search query and sorts urgent first', () => {
		const urgentOnly = filterTriageItems(allItems, {
			tab: 'all',
			urgentOnly: true,
			scope: {},
			search: ''
		});
		expect(urgentOnly.map((i) => i.id)).toEqual(['in-urgent', 'in-problem']);

		const searchHit = filterTriageItems(allItems, {
			tab: 'all',
			urgentOnly: false,
			scope: {},
			search: 'codec'
		});
		expect(searchHit.map((i) => i.id)).toEqual(['in-urgent']);

		const workTab = filterTriageItems(allItems, {
			tab: 'work',
			urgentOnly: false,
			scope: {},
			search: ''
		});
		expect(workTab.map((i) => i.id)).toEqual(['w-req1']);

		const handledTab = filterTriageItems(allItems, {
			tab: 'handled',
			urgentOnly: true,
			scope: {},
			search: ''
		});
		expect(handledTab.map((i) => i.id)).toEqual(['in-handled']);
	});

	it('groups open items into Urgent, Today, Earlier and handled into Handled', () => {
		const visibleOpen = filterTriageItems(allItems, {
			tab: 'all',
			urgentOnly: false,
			scope: {},
			search: ''
		});
		const groups = groupTriageItems(visibleOpen, 'all', NOW);
		expect(groups.map((g) => g.key)).toEqual(['urgent', 'today', 'earlier']);
		expect(groups[0].items.map((i) => i.id)).toEqual(['in-urgent', 'in-problem']);
		expect(groups[1].items.map((i) => i.id)).toEqual(['w-req1', 'in-today']);
		expect(groups[2].items.map((i) => i.id)).toEqual(['in-earlier']);

		const handledVisible = filterTriageItems(allItems, {
			tab: 'handled',
			urgentOnly: false,
			scope: {},
			search: ''
		});
		expect(groupTriageItems(handledVisible, 'handled', NOW).map((g) => g.key)).toEqual(['handled']);
	});

	it('selects next then previous neighbour after resolving an item', () => {
		const visible = flattenGroups(
			groupTriageItems(
				filterTriageItems(allItems, { tab: 'all', urgentOnly: false, scope: {}, search: '' }),
				'all',
				NOW
			)
		);
		expect(nextSelectionAfterResolve(visible, visible[0].id)).toBe(visible[1].id);
		expect(nextSelectionAfterResolve(visible, visible[visible.length - 1].id)).toBe(
			visible[visible.length - 2].id
		);
		expect(nextSelectionAfterResolve([visible[0]], visible[0].id)).toBeUndefined();
		// Resolving middle item B in [A, B, C] prefers C then A.
		const triple = visible.slice(0, 3);
		expect(neighborCandidatesAfterResolve(triple, triple[1].id)).toEqual([
			triple[2].id,
			triple[0].id
		]);
	});

	it('extracts sorted scope options and parses tab aliases safely against prototype keys', () => {
		const opts = triageScopeOptions(allItems);
		expect(opts.teams.map((t) => t.name)).toEqual(['App', 'Platform']);
		expect(opts.projects.map((p) => p.name)).toEqual(['Agentic Org v1.0', 'Office federation']);
		expect(parseTriageTab('approval')).toBe('approvals');
		expect(parseTriageTab('Handled')).toBe('handled');
		expect(parseTriageTab('unknown')).toBe('all');
		expect(parseTriageTab('constructor')).toBe('all');
		expect(parseTriageTab('__proto__')).toBe('all');
		expect(parseTriageTab('toString')).toBe('all');
		expect(isDeniedOutcome('Denied: out of scope')).toBe(true);
		expect(isDeniedOutcome('Approved')).toBe(false);
		expect(splitHref('/work/T-121#review[notes]')).toEqual({
			pathname: '/work/T-121',
			suffix: '#review[notes]'
		});
		expect(splitHref('/work?request=r1#sec[1]')).toEqual({
			pathname: '/work',
			suffix: '?request=r1#sec[1]'
		});
		expect(splitHref('/work/T-121')).toEqual({ pathname: '/work/T-121', suffix: '' });
	});

	it('keeps three primary tabs, five overflow tabs including Snoozed, and accurate queue summary labels', () => {
		expect(PRIMARY_TABS.map((t) => t.id)).toEqual(['all', 'approvals', 'decisions']);
		expect(OVERFLOW_TABS.map((t) => t.id)).toEqual([
			'questions',
			'problems',
			'work',
			'snoozed',
			'handled'
		]);
		expect(isOverflowTab('all')).toBe(false);
		expect(isOverflowTab('approvals')).toBe(false);
		expect(isOverflowTab('decisions')).toBe(false);
		expect(isOverflowTab('questions')).toBe(true);
		expect(isOverflowTab('problems')).toBe(true);
		expect(isOverflowTab('work')).toBe(true);
		expect(isOverflowTab('snoozed')).toBe(true);
		expect(isOverflowTab('handled')).toBe(true);

		expect(parseTriageTab('snooze')).toBe('snoozed');
		expect(parseTriageTab('Snoozed')).toBe('snoozed');
		expect(queueSummaryLabel('all', 'priority')).toBe('Priority first');
		expect(queueSummaryLabel('approvals', 'date')).toBe('By date');
		expect(queueSummaryLabel('snoozed', 'priority')).toBe('Snoozed items');
		expect(queueSummaryLabel('handled', 'priority')).toBe('Handled items');
		expect(queueSummaryLabel('questions', 'date')).toBe('Questions');
		expect(queueSummaryLabel('problems', 'priority')).toBe('Problems');
		expect(queueSummaryLabel('work', 'priority')).toBe('Work');
	});

	it('isolates snoozed items from open waiting count and sorts Snoozed tab soonest-returning first (TASK-81)', () => {
		const withSnoozed: InboxItem[] = [
			...INBOX_ITEMS,
			{
				...INBOX_ITEMS[2],
				id: 'in-snoozed-later',
				title: 'Revisit retention policy',
				state: 'snoozed',
				snoozed_until: minsAhead(48 * 60),
				snooze_note: 'Wait for legal review'
			},
			{
				...INBOX_ITEMS[2],
				id: 'in-snoozed-sooner',
				title: 'Check benchmark output',
				state: 'snoozed',
				snoozed_until: minsAhead(90),
				snooze_note: 'After CI finishes'
			}
		];
		const derived = deriveTriageItems(WORK_ITEMS, SNAPSHOT, 'owner', withSnoozed, NOW);
		// Open count unchanged (still 5); snoozed counted separately.
		expect(openWaitingCount(derived)).toBe(5);
		expect(triageTabCounts(derived).snoozed).toBe(2);
		expect(triageTabCounts(derived).all).toBe(5);

		const snoozedFiltered = filterTriageItems(derived, {
			tab: 'snoozed',
			urgentOnly: true,
			scope: {},
			search: ''
		});
		expect(snoozedFiltered.map((i) => i.id)).toEqual(['in-snoozed-sooner', 'in-snoozed-later']);
		expect(groupTriageItems(snoozedFiltered, 'snoozed', NOW).map((g) => g.key)).toEqual([
			'snoozed'
		]);

		// Searching snooze note matches inside Snoozed tab.
		const noteSearch = filterTriageItems(derived, {
			tab: 'snoozed',
			urgentOnly: false,
			scope: {},
			search: 'legal review'
		});
		expect(noteSearch.map((i) => i.id)).toEqual(['in-snoozed-later']);
	});

	it('supports By date sorting and grouping without Urgent split', () => {
		const byDate = filterTriageItems(allItems, {
			tab: 'all',
			urgentOnly: false,
			scope: {},
			search: '',
			order: 'date'
		});
		expect(byDate.map((i) => i.id)).toEqual([
			'in-urgent',
			'w-req1',
			'in-today',
			'in-problem',
			'in-earlier'
		]);

		const dateGroups = groupTriageItems(byDate, 'all', NOW, 'date');
		expect(dateGroups.map((g) => g.key)).toEqual(['today', 'earlier']);
		expect(dateGroups[0].items.map((i) => i.id)).toEqual([
			'in-urgent',
			'w-req1',
			'in-today',
			'in-problem'
		]);
		expect(dateGroups[1].items.map((i) => i.id)).toEqual(['in-earlier']);
	});

	it('guards openHref, relatedHref, and workHref against external, /search, and unbuilt /work/<ref> paths', () => {
		const urgent = allItems.find((i) => i.id === 'in-urgent');
		expect(urgent?.actorId).toBe('ada');
		expect(urgent?.workHref).toBe('/projects/v1/work');
		expect(urgent?.openHref).toBe('/projects/v1/work');
		expect(urgent?.relatedHref).toBeUndefined();

		const handled = allItems.find((i) => i.id === 'in-handled');
		expect(handled?.createdAgeLabel).toBe('2d ago');
		expect(handled?.ageLabel).toBe('2h ago');

		expect(sanitizeOpenHref('/work/T-121', 'agency-v1')).toBe('/projects/agency-v1/work');
		expect(sanitizeOpenHref('/work//T-121', 'agency-v1')).toBe('/projects/agency-v1/work');
		expect(sanitizeOpenHref('/settings/../work/T-121', 'agency-v1')).toBe(
			'/projects/agency-v1/work'
		);
		expect(sanitizeOpenHref('/work/BUG-84', undefined)).toBe('/work');
		expect(sanitizeOpenHref('/settings/offices', 'agency-v1')).toBe('/settings/offices');
		expect(sanitizeOpenHref('/work?request=r1', 'agency-v1')).toBe('/work?request=r1');
		expect(sanitizeOpenHref(undefined, 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('https://evil.test/phish', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('//evil.test/phish', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/\\evil.test/phish', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('javascript:alert(1)', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/search', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/search?q=release', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/settings/../search', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/settings/../search?q=foo', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/projects/[id]/work', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/(shell)/search', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/(shell)/work/T-121', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/%73earch', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/%2573earch', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/%77ork/T-121', 'agency-v1')).toBe('/projects/agency-v1/work');
		expect(sanitizeOpenHref('/%2577ork/T-121', 'agency-v1')).toBe('/projects/agency-v1/work');
		expect(sanitizeOpenHref('/settings/%2e%2e/search', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/%28shell%29/search', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/projects/%5Bid%5D/work', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/%2f/evil.test', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/%ZZ', 'agency-v1')).toBeUndefined();
		expect(sanitizeOpenHref('/projects/team%23ops/work', 'agency-v1')).toBe(
			'/projects/team%23ops/work'
		);

		// Verify relatedHref on derived items rejects external, normalized /search, bracket, and /work//<ref> paths
		const unsafeItems: InboxItem[] = [
			{
				...INBOX_ITEMS[0],
				id: 'in-ext',
				open: { path: 'https://evil.test/x', label: 'External' }
			},
			{
				...INBOX_ITEMS[0],
				id: 'in-search',
				open: { path: '/settings/../search?q=foo', label: 'Search' }
			},
			{
				...INBOX_ITEMS[0],
				id: 'in-template',
				open: { path: '/projects/[id]/work', label: 'Template' }
			},
			{
				...INBOX_ITEMS[0],
				id: 'in-dup-slash-work',
				open: { path: '/work//T-121', label: 'Work dup' }
			},
			{
				...INBOX_ITEMS[0],
				id: 'in-office',
				open: { path: '/settings/offices', label: 'Offices' }
			}
		];
		const derivedUnsafe = deriveTriageItems([], SNAPSHOT, 'owner', unsafeItems, NOW);
		expect(derivedUnsafe.find((i) => i.id === 'in-ext')?.relatedHref).toBeUndefined();
		expect(derivedUnsafe.find((i) => i.id === 'in-ext')?.openHref).toBeUndefined();
		expect(derivedUnsafe.find((i) => i.id === 'in-search')?.relatedHref).toBeUndefined();
		expect(derivedUnsafe.find((i) => i.id === 'in-search')?.openHref).toBeUndefined();
		expect(derivedUnsafe.find((i) => i.id === 'in-template')?.relatedHref).toBeUndefined();
		expect(derivedUnsafe.find((i) => i.id === 'in-template')?.openHref).toBeUndefined();
		expect(derivedUnsafe.find((i) => i.id === 'in-dup-slash-work')?.relatedHref).toBeUndefined();
		expect(derivedUnsafe.find((i) => i.id === 'in-dup-slash-work')?.openHref).toBe(
			'/projects/v1/work'
		);
		expect(derivedUnsafe.find((i) => i.id === 'in-office')?.relatedHref).toBe('/settings/offices');
	});

	it('validates stored Inbox comments defensively, deduplicates IDs, and sorts chronologically', () => {
		const raw = JSON.stringify([
			{ id: 'c2', text: 'Second note', at: 2000 },
			{ id: 'c2', text: 'Duplicate ID should be skipped', at: 2500 },
			{ id: 'bad-blank', text: '   ', at: 1500 },
			{ id: 'bad-long', text: 'x'.repeat(2001), at: 1600 },
			{ id: 'bad-at', text: 'Nope', at: Number.NaN },
			{ id: 'c1', text: '  First note  ', at: 1000 },
			null,
			'not-an-object'
		]);
		expect(parseInboxCommentsJson(raw)).toEqual([
			{ id: 'c1', text: 'First note', at: 1000 },
			{ id: 'c2', text: 'Second note', at: 2000 }
		]);
		expect(parseInboxCommentsJson('not json')).toEqual([]);
		expect(parseInboxCommentsJson(null)).toEqual([]);
	});

	it('uses reply-cutoff wording for Chat asks/approvals instead of claiming they are expired', () => {
		const cutoff = new Date(NOW + 5 * 60_000).toISOString();
		const askItem: InboxItem = {
			...INBOX_ITEMS[2],
			id: 'office:msg:ask-cutoff',
			source: 'Chat ask',
			expires_at: cutoff
		};
		const [before] = deriveTriageItems([], SNAPSHOT, 'owner', [askItem], NOW);
		expect(before?.expiresLabel).toBe('Reply cutoff in 5m');
		expect(before?.auditChecks).toContain('Reply cutoff in 5m');

		// 20 seconds before cutoff must still read as upcoming in both badge and Request history.
		const [subMinute] = deriveTriageItems(
			[],
			SNAPSHOT,
			'owner',
			[askItem],
			Date.parse(cutoff) - 20_000
		);
		expect(subMinute?.expiresLabel).toBe('Reply cutoff in 1m');
		expect(subMinute?.auditChecks).toContain('Reply cutoff in 1m');
		expect(subMinute?.auditChecks).not.toContain('Expired');

		const [after] = deriveTriageItems([], SNAPSHOT, 'owner', [askItem], NOW + 6 * 60_000);
		expect(after?.expiresLabel).toBe('Past reply cutoff');
		expect(after?.auditChecks).toContain('Past reply cutoff');

		const mailboxItem: InboxItem = {
			...askItem,
			id: 'office:msg:mail-expiry',
			source: 'Chat message'
		};
		const [mailBefore] = deriveTriageItems([], SNAPSHOT, 'owner', [mailboxItem], NOW);
		expect(mailBefore?.expiresLabel).toBe('Expires in 5m');
		expect(mailBefore?.auditChecks).toContain('Expires in 5m');
		const [mailSubMinute] = deriveTriageItems(
			[],
			SNAPSHOT,
			'owner',
			[mailboxItem],
			Date.parse(cutoff) - 20_000
		);
		expect(mailSubMinute?.expiresLabel).toBe('Expires in 1m');
		expect(mailSubMinute?.auditChecks).toContain('Expires in 1m');
		const [mailAfter] = deriveTriageItems([], SNAPSHOT, 'owner', [mailboxItem], NOW + 6 * 60_000);
		expect(mailAfter?.expiresLabel).toBe('Expired');
		expect(mailAfter?.auditChecks).toContain('Expired');
	});
});

describe('tool approval cards', () => {
	const UNKNOWN_TEAM = '01a23558-7c62-70db-af16-ac0b0d274fe3';
	const approval = (id: string, team: string, state: InboxItem['state'] = 'open'): InboxItem => ({
		id,
		kind: 'approval',
		source: 'Tool approval',
		title: 'Ada requests approval to use Bash',
		who: { id: 'ada', name: 'Ada', kind: 'agent' },
		team: { id: team, name: team },
		why: 'Approval required for tool Bash.',
		created_at: minsAgo(4),
		actions: ['approve', 'deny'],
		state
	});

	it('names teams from the snapshot, hides unresolved ids and invents no project or risk', () => {
		const items = deriveTriageItems(
			[],
			SNAPSHOT,
			'owner',
			[
				approval('a', UNKNOWN_TEAM),
				approval('b', 'platform'),
				approval('c', UNKNOWN_TEAM, 'handled')
			],
			NOW
		);
		const byId = new Map(items.map((i) => [i.id, i]));
		expect(byId.get('a')).toMatchObject({ kindDisplay: 'Approval · Tool approval' });
		for (const id of ['a', 'c']) {
			expect(byId.get(id)?.teamName).toBeUndefined();
			expect(byId.get(id)?.projectName).toBeUndefined();
		}
		expect(byId.get('b')?.teamName).toBe('Platform');
		expect(byId.get('b')?.decision?.risk).toBeUndefined();
		expect(byId.get('a')?.decision?.recRiskLabel).toBeUndefined();
		expect(byId.get('a')?.decision?.auditChecks.join(' ')).not.toContain(UNKNOWN_TEAM);
	});

	it('keeps optional work and command context on approval detail and spotlight', () => {
		const work_ref = { key: 'T-A12', title: 'Run checks' };
		const command_preview = 'cargo test --locked';
		const context = { work_ref, command_preview };
		const items = deriveTriageItems(
			[],
			SNAPSHOT,
			'owner',
			[
				{ ...approval('a', 'platform'), ...context },
				approval('b', 'platform'),
				{ ...approval('c', 'platform', 'handled'), ...context }
			],
			NOW
		);
		const byId = new Map(items.map((item) => [item.id, item]));
		for (const id of ['a', 'c']) {
			expect(byId.get(id)).toMatchObject({
				workRef: 'T-A12',
				workRefDisplay: 'T-A12 · Run checks',
				commandPreview: command_preview
			});
		}
		expect(byId.get('a')?.decision).toMatchObject({
			workRef: work_ref,
			commandPreview: command_preview
		});
		expect(byId.get('b')?.commandPreview).toBeUndefined();
		expect(byId.get('b')?.decision?.workRef).toBeUndefined();
		expect(byId.get('b')?.decision?.commandPreview).toBeUndefined();
		for (const id of ['a', 'b']) {
			const item = byId.get(id)!;
			const { body: detail } = render(InboxDetailRequestFields, {
				props: { item, isAskReplyCutoff: false, onCopyWorkRef: () => {} }
			});
			const { body: spotlight } = render(DecisionSpotlight, {
				props: {
					spotlight: [item.decision!],
					organizationId: 'org-1',
					snapshot: SNAPSHOT,
					isDayOne: false,
					onRefresh: async () => {}
				}
			});
			for (const body of [detail, spotlight]) {
				if (id === 'a') {
					expect(body).toContain('T-A12 · Run checks');
					expect(body).toContain('Command preview');
					expect(body).toContain(command_preview);
				} else {
					expect(body).not.toContain('Command preview');
					expect(body).not.toContain('T-A12 · Run checks');
				}
			}
		}
	});
});

describe('offboarded and deactivated member display names (TASK-438)', () => {
	const FORMER_UUID = '99153d0c-4e12-7c9b-915c-ab6f55197b4d';
	const MISSING_UUID = '99253d0c-4e12-7c9b-915c-ab6f55197b4e';

	it('renders stored display name and proper initials for offboarded members across open, snoozed, and handled items', () => {
		const snapshotWithFormer: OrgSnapshot = {
			...SNAPSHOT,
			members: [
				...SNAPSHOT.members,
				{
					id: FORMER_UUID,
					kind: 'agent',
					name: 'Tess Admin',
					version: 1,
					agent: {
						role: 'Admin',
						title: 'Admin',
						runtime: 'claude_code',
						messaging_name: 'tess-admin',
						status: 'offboarded',
						offboarded_at: minsAgo(60)
					}
				}
			]
		};
		const items = deriveTriageItems(
			[],
			snapshotWithFormer,
			'owner',
			[
				// 1) Open item whose wire payload only sent the raw UUID, resolved via offboarded snapshot record.
				{
					id: 'in-former-open',
					kind: 'question',
					source: 'Chat ask',
					title: 'Open historical ask',
					who: { id: FORMER_UUID, name: FORMER_UUID, kind: 'agent' },
					why: 'Follow-up needed.',
					created_at: minsAgo(30),
					actions: ['reply'],
					state: 'open'
				},
				// 2) Handled historical item whose wire payload only sent the raw UUID.
				{
					id: 'in-former-handled',
					kind: 'question',
					source: 'Chat ask',
					title: 'Handled historical ask',
					who: { id: FORMER_UUID, name: FORMER_UUID, kind: 'agent' },
					why: 'Already answered.',
					created_at: minsAgo(90),
					actions: [],
					state: 'handled',
					handled: { outcome: 'Answered', at: minsAgo(15) }
				},
				// 3) Snoozed item authored by a member absent from snapshot.members, with stored member_name.
				{
					id: 'in-missing-named',
					kind: 'question',
					source: 'Chat message',
					title: 'Snoozed historical message',
					who: { id: MISSING_UUID, name: 'Tess Admin', kind: 'agent' },
					why: 'Check tomorrow.',
					created_at: minsAgo(50),
					actions: ['reply'],
					state: 'snoozed',
					snoozed_until: minsAgo(-60)
				},
				// 4) Handled item authored by a member absent from snapshot.members AND lacking a stored name.
				{
					id: 'in-missing-uuid-only',
					kind: 'question',
					source: 'Chat ask',
					title: 'Historical ask without name',
					who: { id: MISSING_UUID, name: MISSING_UUID, kind: 'agent' },
					why: 'Old history.',
					created_at: minsAgo(120),
					actions: [],
					state: 'handled',
					handled: { outcome: 'Dismissed', at: minsAgo(10) }
				}
			],
			NOW
		);

		const byId = new Map(items.map((i) => [i.id, i]));
		expect(byId.get('in-former-open')).toMatchObject({
			actorName: 'Tess Admin',
			actorInitials: 'TA',
			actorRole: 'Admin · Offboarded'
		});
		expect(byId.get('in-former-handled')).toMatchObject({
			actorName: 'Tess Admin',
			actorInitials: 'TA',
			actorRole: 'Admin · Offboarded'
		});
		expect(byId.get('in-missing-named')).toMatchObject({
			actorName: 'Tess Admin',
			actorInitials: 'TA'
		});
		expect(byId.get('in-missing-uuid-only')).toMatchObject({
			actorName: 'Former member',
			actorInitials: 'FM'
		});
		for (const item of items) {
			expect(item.actorName).not.toContain('99153d0c');
			expect(item.actorName).not.toContain('99253d0c');
			expect(item.actorInitials).not.toBe('99');
		}
	});
});
