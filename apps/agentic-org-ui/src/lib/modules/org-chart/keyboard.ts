// Keyboard tree navigation for the reporting tree (TEAM-10), as in the WAI-ARIA tree pattern, between the nodes'
// profile links: Up and Down move through what is shown, Right opens a collapsed manager or goes to their first
// report, Left closes an open manager or goes to the manager, Home and End go to the first and last node shown.
import { visibleOrder, type NavNode } from './tree';

export type TreeMove = { focus: string } | { expand: string } | { collapse: string } | undefined;

export const TREE_KEYS = ['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End'];

export function treeMove(
	key: string,
	currentId: string,
	tree: { roots: NavNode[] },
	collapsed: ReadonlySet<string>
): TreeMove {
	const shown = visibleOrder(tree, collapsed);
	const i = shown.findIndex((n) => n.employee.id === currentId);
	const node = shown[i];
	if (!node) return undefined;
	const at = (j: number) => {
		const target = shown[j];
		return target && target !== node ? { focus: target.employee.id } : undefined;
	};
	const open = node.children.length > 0 && !collapsed.has(currentId);
	switch (key) {
		case 'ArrowDown':
			return at(i + 1);
		case 'ArrowUp':
			return at(i - 1);
		case 'Home':
			return at(0);
		case 'End':
			return at(shown.length - 1);
		case 'ArrowRight':
			if (node.children.length === 0) return undefined;
			return open ? { focus: node.children[0].employee.id } : { expand: currentId };
		case 'ArrowLeft':
			if (open) return { collapse: currentId };
			return node.parentId ? { focus: node.parentId } : undefined;
		default:
			return undefined;
	}
}

// The same walk for the canvas, where Left and Right are taken by siblings: Up goes to the manager (the parent
// team), Down to the first report, or opens a collapsed node first; "-" closes an open node and "+" opens a closed
// one; Home and End go to the first and last node shown.
export const CANVAS_KEYS = [
	'ArrowUp',
	'ArrowDown',
	'ArrowLeft',
	'ArrowRight',
	'Home',
	'End',
	'+',
	'=',
	'-'
];

/** The canvas's flat items as the tree the walk reads: matches buildForest's cycle guard and title order. */
export function canvasNavTree(
	items: readonly { id: string; parentId?: string; title?: string }[]
): {
	roots: NavNode[];
} {
	const nodes = new Map<string, NavNode>();
	const byId = new Map<string, { id: string; parentId?: string; title?: string }>();
	for (const it of items) {
		nodes.set(it.id, { employee: { id: it.id }, children: [] });
		byId.set(it.id, it);
	}
	const wouldCycle = (startId: string, parentId: string): boolean => {
		const seen = new Set<string>([startId]);
		let cur: string | undefined = parentId;
		while (cur) {
			if (seen.has(cur)) return true;
			seen.add(cur);
			cur = byId.get(cur)?.parentId;
		}
		return false;
	};
	const roots: NavNode[] = [];
	for (const it of items) {
		const node = nodes.get(it.id)!;
		const up =
			it.parentId && it.parentId !== it.id && !wouldCycle(it.id, it.parentId)
				? nodes.get(it.parentId)
				: undefined;
		if (up) node.parentId = it.parentId;
		(up ? up.children : roots).push(node);
	}
	if (items.some((it) => it.title !== undefined)) {
		const byTitle = (a: NavNode, b: NavNode) =>
			(byId.get(a.employee.id)?.title ?? '').localeCompare(
				byId.get(b.employee.id)?.title ?? '',
				undefined,
				{ sensitivity: 'base' }
			);
		const sortTree = (list: NavNode[]) => {
			list.sort(byTitle);
			for (const n of list) sortTree(n.children);
		};
		sortTree(roots);
	}
	return { roots };
}

export function canvasMove(
	key: string,
	currentId: string,
	tree: { roots: NavNode[] },
	collapsed: ReadonlySet<string>
): TreeMove {
	const shown = visibleOrder(tree, collapsed);
	const node = shown.find((n) => n.employee.id === currentId);
	if (!node) return undefined;
	const focusOn = (target: NavNode | undefined) =>
		target && target !== node ? { focus: target.employee.id } : undefined;
	const up = node.parentId ? shown.find((n) => n.employee.id === node.parentId) : undefined;
	const siblings = up ? up.children : tree.roots;
	const at = siblings.indexOf(node);
	const hasReports = node.children.length > 0;
	const open = hasReports && !collapsed.has(currentId);
	switch (key) {
		case 'ArrowUp':
			return focusOn(up);
		case 'ArrowDown':
			if (!hasReports) return undefined;
			return open ? focusOn(node.children[0]) : { expand: currentId };
		case 'ArrowLeft':
			return focusOn(siblings[at - 1]);
		case 'ArrowRight':
			return focusOn(siblings[at + 1]);
		case 'Home':
			return focusOn(shown[0]);
		case 'End':
			return focusOn(shown[shown.length - 1]);
		case '+':
		case '=':
			return hasReports && !open ? { expand: currentId } : undefined;
		case '-':
			return open ? { collapse: currentId } : undefined;
		default:
			return undefined;
	}
}
