import { describe, expect, it } from 'vitest';
import { sendsOnKey } from './model-composer';

const key = (over: Partial<Parameters<typeof sendsOnKey>[0]> = {}) => ({
	key: 'Enter',
	shiftKey: false,
	metaKey: false,
	ctrlKey: false,
	isComposing: false,
	keyCode: 13,
	...over
});

describe('sendsOnKey', () => {
	it('sends on Enter', () => expect(sendsOnKey(key(), true)).toBe(true));
	it('adds a new line on Shift+Enter', () =>
		expect(sendsOnKey(key({ shiftKey: true }), true)).toBe(false));
	it('never sends while composing (IME)', () => {
		expect(sendsOnKey(key({ isComposing: true }), true)).toBe(false);
		expect(sendsOnKey(key({ keyCode: 229 }), true)).toBe(false);
		expect(sendsOnKey(key({ isComposing: true, ctrlKey: true }), true)).toBe(false);
	});
	it('still sends on Ctrl or Cmd+Enter when Enter sends is off', () => {
		expect(sendsOnKey(key(), false)).toBe(false);
		expect(sendsOnKey(key({ ctrlKey: true }), false)).toBe(true);
		expect(sendsOnKey(key({ metaKey: true }), false)).toBe(true);
	});
	it('ignores other keys', () => expect(sendsOnKey(key({ key: 'a' }), true)).toBe(false));
});
