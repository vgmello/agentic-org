import { describe, expect, it } from 'vitest';
import { PRESENCE_WORD, decodePresence, decodePresenceCards } from './presence';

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
