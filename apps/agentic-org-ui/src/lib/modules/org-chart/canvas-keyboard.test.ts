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

	it('orders siblings by title to match visual layout and safely breaks cycles', () => {
		const titled = canvasNavTree([
			{ id: 'r', title: 'CEO' },
			{ id: 'z', parentId: 'r', title: 'Zebra' },
			{ id: 'a', parentId: 'r', title: 'Alpha' },
			{ id: 'm', parentId: 'r', title: 'Middle' }
		]);
		expect(canvasMove('ArrowDown', 'r', titled, none)).toEqual({ focus: 'a' });
		expect(canvasMove('ArrowRight', 'a', titled, none)).toEqual({ focus: 'm' });
		expect(canvasMove('ArrowRight', 'm', titled, none)).toEqual({ focus: 'z' });
		expect(canvasMove('ArrowLeft', 'a', titled, none)).toBeUndefined();

		const cyclic = canvasNavTree([
			{ id: 'p1', parentId: 'p2', title: 'One' },
			{ id: 'p2', parentId: 'p1', title: 'Two' },
			{ id: 'self', parentId: 'self', title: 'Self' }
		]);
		expect(cyclic.roots.map((n) => n.employee.id)).toEqual(['p1', 'self', 'p2']);
	});
});
