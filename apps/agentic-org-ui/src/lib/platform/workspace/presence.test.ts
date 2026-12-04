import { describe, expect, it } from 'vitest';
import {
	PRESENCE_TONE,
	PRESENCE_TONE_VAR,
	PRESENCE_WORD,
	decodeExternalMemberSession,
	decodeExternalSession,
	decodeLeaseState,
	decodePresence,
	decodePresenceCards,
	decodeSessionMode,
	presenceColor,
	resolveExternalSessions,
	type ExternalSessionSummary,
	type PresenceId
} from './presence';

describe('presence words', () => {
	it.each([
		['available', 'Available'],
		['busy', 'Working'],
		['needs_you', 'Needs you'],
		['waiting_for_answer', 'Waiting for an answer'],
		['unable_to_run', 'Unable to run'],
		['paused', 'Paused']
	])('%s reads as %s', (wire, word) => {
		const id = decodePresence(wire);
		expect(id && PRESENCE_WORD[id]).toBe(word);
	});

	it.each([['idle'], ['asleep'], ['teleporting'], ['toString'], [''], [null], [3]])(
		'%s claims nothing',
		(wire) => {
			expect(decodePresence(wire)).toBeUndefined();
		}
	);

	it('keeps only cards with an id and a known word', () => {
		expect(
			decodePresenceCards([
				{ id: 'kai', presence: 'busy' },
				{ id: 'ana', presence: 'teleporting' },
				{ presence: 'available' },
				'junk'
			])
		).toEqual({ words: { kai: 'working' }, tasks: {}, externalSessions: {} });
	});

	it('keeps a current task key only when present and non-empty', () => {
		expect(
			decodePresenceCards([
				{ id: 'kai', presence: 'busy', current_task_id: 'T-A1' },
				{ id: 'ana', presence: 'available' },
				{ id: 'leo', presence: 'available', current_task_id: '' },
				{ id: 'mia', presence: 'teleporting', current_task_id: 'T-A2' }
			]).tasks
		).toEqual({ kai: 'T-A1', mia: 'T-A2' });
	});
});

describe('external session decoding (fail-closed)', () => {
	const validSummary = {
		harness: 'Claude Code',
		connected_office_id: 'office-1',
		connected_office_name: 'HQ',
		lease_state: 'active',
		lease_expires_at: '2026-12-05T20:00:00.000Z'
	};

	it('decodes known session modes and lease states and rejects unknown values', () => {
		expect(decodeSessionMode('external')).toBe('external');
		expect(decodeSessionMode('office_managed')).toBe('office_managed');
		expect(decodeSessionMode('local_human')).toBe('local_human');
		expect(decodeSessionMode('hybrid')).toBeUndefined();
		expect(decodeSessionMode('toString')).toBeUndefined();

		expect(decodeLeaseState('active')).toBe('active');
		expect(decodeLeaseState('expiring')).toBe('expiring');
		expect(decodeLeaseState('expired')).toBe('expired');
		expect(decodeLeaseState('revoked')).toBeUndefined();
	});

	it('decodes active, expiring, and expired external sessions and strips private fields', () => {
		for (const state of ['active', 'expiring', 'expired'] as const) {
			const decoded = decodeExternalMemberSession('external', {
				...validSummary,
				lease_state: state,
				hostname: 'laptop.local',
				workspace_path: '/Users/dev/secret',
				workspace_label: 'laptop:~/src/app'
			});
			expect(decoded).toEqual({ ...validSummary, lease_state: state });
			expect(decoded).not.toHaveProperty('hostname');
			expect(decoded).not.toHaveProperty('workspace_path');
			expect(decoded).not.toHaveProperty('workspace_label');
		}
	});

	it('omits harness gracefully when absent or blank', () => {
		const withoutHarness = decodeExternalMemberSession('external', {
			connected_office_id: 'office-1',
			connected_office_name: 'HQ',
			lease_state: 'expiring',
			lease_expires_at: '2026-12-05T20:00:00.000Z'
		});
		expect(withoutHarness).toEqual({
			connected_office_id: 'office-1',
			connected_office_name: 'HQ',
			lease_state: 'expiring',
			lease_expires_at: '2026-12-05T20:00:00.000Z'
		});
		expect(withoutHarness && 'harness' in withoutHarness).toBe(false);

		const blankHarness = decodeExternalSession({ ...validSummary, harness: '   ' });
		expect(blankHarness && 'harness' in blankHarness).toBe(false);
	});

	it('fails closed for non-external modes even when external_session is attached', () => {
		expect(decodeExternalMemberSession('office_managed', validSummary)).toBeUndefined();
		expect(decodeExternalMemberSession('local_human', validSummary)).toBeUndefined();
		expect(decodeExternalMemberSession(undefined, validSummary)).toBeUndefined();
		expect(decodeExternalMemberSession('unknown', validSummary)).toBeUndefined();
	});

	it('fails closed when external_session is missing required fields or has invalid lease_state', () => {
		expect(decodeExternalMemberSession('external', undefined)).toBeUndefined();
		expect(decodeExternalMemberSession('external', null)).toBeUndefined();
		expect(
			decodeExternalMemberSession('external', { ...validSummary, lease_state: 'bogus' })
		).toBeUndefined();
		expect(
			decodeExternalMemberSession('external', { ...validSummary, connected_office_name: '' })
		).toBeUndefined();
		expect(
			decodeExternalMemberSession('external', { ...validSummary, connected_office_id: '' })
		).toBeUndefined();
		expect(
			decodeExternalMemberSession('external', { ...validSummary, lease_expires_at: '' })
		).toBeUndefined();
	});

	it('decodes externalSessions in decodePresenceCards fail-closed', () => {
		const cards = decodePresenceCards([
			{
				id: 'ada',
				presence: 'busy',
				session_mode: 'external',
				external_session: validSummary
			},
			{
				id: 'ben',
				presence: 'available',
				session_mode: 'office_managed',
				external_session: validSummary
			},
			{
				id: 'cy',
				presence: 'available',
				session_mode: 'external',
				external_session: { ...validSummary, lease_state: 'expiring', harness: undefined }
			},
			{
				id: 'dan',
				presence: 'offline',
				session_mode: 'external'
			}
		]);
		expect(cards.externalSessions).toEqual({
			ada: validSummary,
			cy: {
				connected_office_id: 'office-1',
				connected_office_name: 'HQ',
				lease_state: 'expiring',
				lease_expires_at: '2026-12-05T20:00:00.000Z'
			}
		});
	});

	it('resolveExternalSessions falls back to snapshot before ready and clears revoked sessions once ready', () => {
		const snapshotMembers = [
			{ id: 'ada', session_mode: 'external', external_session: validSummary },
			{ id: 'ben', session_mode: 'office_managed', external_session: validSummary }
		];
		const preReady = resolveExternalSessions({}, false, snapshotMembers);
		expect(preReady).toEqual({ ada: validSummary });

		const postRevoke = resolveExternalSessions({}, true, snapshotMembers);
		expect(postRevoke).toEqual({});

		const updated: ExternalSessionSummary = {
			...validSummary,
			lease_state: 'expired'
		};
		expect(resolveExternalSessions({ ada: updated }, false, snapshotMembers)).toEqual({
			ada: updated
		});
	});
});

describe('presence colours', () => {
	const ids = Object.keys(PRESENCE_WORD) as PresenceId[];

	it('gives every presence word exactly one tone and one theme token', () => {
		expect(Object.keys(PRESENCE_TONE).sort()).toEqual([...ids].sort());
		for (const id of ids) {
			expect(PRESENCE_TONE_VAR).toHaveProperty(PRESENCE_TONE[id]);
			expect(presenceColor(id)).toMatch(/^var\(--[a-z-]+\)$/);
		}
	});

	it('maps the core words to the semantic tokens', () => {
		expect(presenceColor('working')).toBe('var(--tone-accent)');
		expect(presenceColor('available')).toBe('var(--tone-ok)');
		expect(presenceColor('waiting_answer')).toBe('var(--tone-warn)');
		expect(presenceColor('unable_to_run')).toBe('var(--tone-bad)');
		expect(presenceColor('paused')).toBe('var(--fg-muted)');
		expect(presenceColor('offline')).toBe('var(--fg-muted)');
		expect(presenceColor('unknown')).toBe('var(--fg-muted)');
	});
});
