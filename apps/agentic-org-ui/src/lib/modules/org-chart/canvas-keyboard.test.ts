import { describe, expect, it } from 'vitest';
import { canvasMove, canvasNavTree } from './keyboard';

// ceo → (ann → (ann1, ann2), bob → (bob1)); a second root, zed.
const tree = canvasNavTree([
	{ id: 'ceo' },
	{ id: 'ann', parentId: 'ceo' },
	{ id: 'bob', parentId: 'ceo' },
	{ id: 'ann1', parentId: 'ann' },
	{ id: 'ann2', parentId: 'ann' },
	{ id: 'bob1', parentId: 'bob' },
	{ id: 'zed' }
]);
const none = new Set<string>();

describe('canvasMove', () => {
	it('Up goes to the manager, and nowhere from a root', () => {
		expect(canvasMove('ArrowUp', 'ann1', tree, none)).toEqual({ focus: 'ann' });
		expect(canvasMove('ArrowUp', 'ceo', tree, none)).toBeUndefined();
	});

	it('Down goes to the first report, opens a collapsed manager first, and stops at a leaf', () => {
		expect(canvasMove('ArrowDown', 'ceo', tree, none)).toEqual({ focus: 'ann' });
		expect(canvasMove('ArrowDown', 'ceo', tree, new Set(['ceo']))).toEqual({ expand: 'ceo' });
		expect(canvasMove('ArrowDown', 'ann1', tree, none)).toBeUndefined();
	});

	it('Left and Right move between siblings without wrapping, roots included', () => {
		expect(canvasMove('ArrowRight', 'ann', tree, none)).toEqual({ focus: 'bob' });
		expect(canvasMove('ArrowLeft', 'bob', tree, none)).toEqual({ focus: 'ann' });
		expect(canvasMove('ArrowLeft', 'ann', tree, none)).toBeUndefined();
		expect(canvasMove('ArrowRight', 'bob', tree, none)).toBeUndefined();
		expect(canvasMove('ArrowRight', 'ceo', tree, none)).toEqual({ focus: 'zed' });
	});

	it('Home and End go to the first and last node shown', () => {
		expect(canvasMove('Home', 'bob1', tree, none)).toEqual({ focus: 'ceo' });
		expect(canvasMove('End', 'ceo', tree, none)).toEqual({ focus: 'zed' });
		expect(canvasMove('End', 'ceo', tree, new Set(['ceo']))).toEqual({ focus: 'zed' });
		expect(canvasMove('Home', 'ceo', tree, none)).toBeUndefined();
	});

	it('+ opens a closed manager and - closes an open one', () => {
		expect(canvasMove('+', 'ann', tree, new Set(['ann']))).toEqual({ expand: 'ann' });
		expect(canvasMove('+', 'ann', tree, none)).toBeUndefined();
		expect(canvasMove('-', 'ann', tree, none)).toEqual({ collapse: 'ann' });
		expect(canvasMove('-', 'ann1', tree, none)).toBeUndefined();
	});

	it('ignores other keys and nodes that are hidden', () => {
		expect(canvasMove('x', 'ann', tree, none)).toBeUndefined();
		expect(canvasMove('ArrowUp', 'ann1', tree, new Set(['ann']))).toBeUndefined();
	});
});
