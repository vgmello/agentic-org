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
		).toEqual({ kai: 'working' });
	});
});
