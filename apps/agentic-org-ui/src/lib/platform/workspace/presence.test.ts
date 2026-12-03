import { describe, expect, it } from 'vitest';
import {
	PRESENCE_TONE,
	PRESENCE_TONE_VAR,
	PRESENCE_WORD,
	decodePresence,
	decodePresenceCards,
	presenceColor,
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
		).toEqual({ words: { kai: 'working' }, tasks: {} });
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
