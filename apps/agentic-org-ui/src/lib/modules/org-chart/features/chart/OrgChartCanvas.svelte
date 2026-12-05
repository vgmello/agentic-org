<script lang="ts">
	import { tick } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import Users from '@lucide/svelte/icons/users';
	import type { ExternalSessionSummary, OrgSnapshot } from '$lib/proto';
	import {
		buildPeopleCanvasItems,
		buildTeamCanvasItems,
		hotPathIds,
		layoutCanvasTree,
		type CanvasNodeData,
		type OrgCanvasMode
	} from '../../canvas-layout';
	import { CANVAS_KEYS, canvasMove, canvasNavTree } from '../../keyboard';
	import type { ChartEmployee } from '../../types';
	import type { NodeAction } from './ChartNode.svelte';
	import OrgCanvasBar from './OrgCanvasBar.svelte';
	import CanvasNode from './CanvasNode.svelte';
	import OrgChartInspector from './OrgChartInspector.svelte';
	import OrgChartZoomDock from './OrgChartZoomDock.svelte';

	let {
		employees,
		ownerId,
		snapshot,
		externalSessions,
		canMove = false,
		onaction
	}: {
		employees: readonly ChartEmployee[];
		ownerId: string;
		snapshot: OrgSnapshot | null;
		externalSessions?: Readonly<Record<string, ExternalSessionSummary>>;
		canMove?: boolean;
		onaction?: (action: NodeAction, employee: ChartEmployee) => void;
	} = $props();

	let mode = $state<OrgCanvasMode>('teams');
	let searchQuery = $state('');
	let searchOpen = $state(false);
	let selectedId = $state<string | undefined>(undefined);
	let inspectorOpen = $state(true);

	const collapsed = new SvelteSet<string>();

	let viewportEl = $state<HTMLElement | null>(null);
	let panX = $state(24);
	let panY = $state(24);
	let zoom = $state(1);
	let dragging = $state(false);
	let dragStart = { x: 0, y: 0, panX: 0, panY: 0 };

	const items = $derived<CanvasNodeData[]>(
		mode === 'teams'
			? buildTeamCanvasItems(snapshot, employees)
			: buildPeopleCanvasItems(employees, ownerId)
	);
	const layout = $derived(layoutCanvasTree(items, collapsed));
	const effectiveSelectedId = $derived(
		selectedId && layout.byId.has(selectedId) ? selectedId : layout.nodes[0]?.data.id
	);
	const selectedData = $derived(
		effectiveSelectedId ? layout.byId.get(effectiveSelectedId) : undefined
	);
	// Roving tab stop: one visible node is always in the Tab order, even if the selected node is collapsed.
	const visibleIds = $derived(new Set(layout.nodes.map((n) => n.data.id)));
	let focusId = $state<string | undefined>(undefined);
	const focusableId = $derived(
		focusId && visibleIds.has(focusId)
			? focusId
			: effectiveSelectedId && visibleIds.has(effectiveSelectedId)
				? effectiveSelectedId
				: layout.nodes[0]?.data.id
	);
	const navTree = $derived(canvasNavTree(items));
	const hotIds = $derived(hotPathIds(layout.byId, effectiveSelectedId));
	const searchResults = $derived.by(() => {
		const q = searchQuery.trim().toLowerCase();
		if (!q) return [];
		return items
			.filter(
				(it) =>
					it.title.toLowerCase().includes(q) ||
					it.subtitle.toLowerCase().includes(q) ||
					it.meta.toLowerCase().includes(q)
			)
			.slice(0, 8);
	});
	const employeeById = $derived.by(() => {
		const out: Record<string, ChartEmployee> = {};
		for (const e of employees) out[e.id] = e;
		return out;
	});
	const directChildren = $derived(
		effectiveSelectedId ? items.filter((it) => it.parentId === effectiveSelectedId) : []
	);
	const parentItem = $derived(
		selectedData?.parentId ? layout.byId.get(selectedData.parentId) : undefined
	);
	const teamMembers = $derived(
		selectedData?.kind === 'team' && selectedData.memberIds
			? selectedData.memberIds
					.map((id) => employeeById[id])
					.filter((m): m is ChartEmployee => Boolean(m))
			: []
	);

	function clampZoom(next: number): number {
		return Math.min(1.8, Math.max(0.45, Math.round(next * 100) / 100));
	}
	function fitView() {
		if (!viewportEl) {
			zoom = 1;
			panX = 24;
			panY = 24;
			return;
		}
		const rect = viewportEl.getBoundingClientRect();
		if (rect.width <= 0 || rect.height <= 0) return;
		const scaleX = (rect.width - 48) / Math.max(layout.width, 320);
		const scaleY = (rect.height - 72) / Math.max(layout.height, 240);
		const nextZoom = clampZoom(Math.min(1, scaleX, scaleY));
		zoom = nextZoom;
		panX = Math.max(16, Math.round((rect.width - layout.width * nextZoom) / 2));
		panY = 24;
	}
	function centerOnNode(id: string) {
		const node = layout.nodes.find((n) => n.data.id === id);
		if (!node || !viewportEl) return;
		const rect = viewportEl.getBoundingClientRect();
		panX = Math.round(rect.width / 2 - (node.x + node.w / 2) * zoom);
		panY = Math.round(rect.height / 2 - (node.y + node.h / 2) * zoom);
	}
	function expandAncestors(id: string) {
		let cur = layout.byId.get(id)?.parentId;
		let guard = 0;
		while (cur && guard++ < 40) {
			collapsed.delete(cur);
			cur = layout.byId.get(cur)?.parentId;
		}
	}
	function jumpTo(id: string) {
		expandAncestors(id);
		selectedId = id;
		focusId = id;
		inspectorOpen = true;
		searchOpen = false;
		searchQuery = '';
		void tick().then(() => {
			centerOnNode(id);
			viewportEl
				?.querySelector<HTMLElement>(`[data-canvas-node="${CSS.escape(id)}"]`)
				?.focus({ preventScroll: true });
		});
	}

	function selectNode(id: string) {
		selectedId = id;
		focusId = id;
		inspectorOpen = true;
	}

	/** Pan just far enough that the node is whole inside the viewport, with a margin. */
	function scrollIntoView(id: string) {
		const node = layout.nodes.find((n) => n.data.id === id);
		if (!node || !viewportEl) return;
		const rect = viewportEl.getBoundingClientRect();
		const margin = 24;
		const fit = (pan: number, start: number, size: number, view: number) => {
			const lo = start * zoom + pan;
			const hi = lo + size * zoom;
			if (lo < margin) return pan + (margin - lo);
			if (hi > view - margin) return pan - (hi - (view - margin));
			return pan;
		};
		panX = Math.round(fit(panX, node.x, node.w, rect.width));
		panY = Math.round(fit(panY, node.y, node.h, rect.height));
	}

	function focusNode(id: string) {
		focusId = id;
		void tick().then(() => {
			viewportEl
				?.querySelector<HTMLElement>(`[data-canvas-node="${CSS.escape(id)}"]`)
				?.focus({ preventScroll: true });
			scrollIntoView(id);
		});
	}

	function handleNodeKeydown(id: string, event: KeyboardEvent) {
		if (event.altKey || event.ctrlKey || event.metaKey || !CANVAS_KEYS.includes(event.key)) return;
		event.preventDefault();
		const move = canvasMove(event.key, id, navTree, collapsed);
		if (!move) return;
		if ('focus' in move) focusNode(move.focus);
		else if ('expand' in move) {
			collapsed.delete(move.expand);
			void tick().then(() => scrollIntoView(move.expand));
		} else if ('collapse' in move) {
			collapsed.add(move.collapse);
			void tick().then(() => scrollIntoView(move.collapse));
		}
	}
	function toggleCollapse(id: string, event: MouseEvent) {
		event.stopPropagation();
		if (collapsed.has(id)) {
			collapsed.delete(id);
			return;
		}
		const hadFocusInViewport = Boolean(viewportEl?.contains(document.activeElement));
		collapsed.add(id);
		void tick().then(() => {
			if (focusId && !visibleIds.has(focusId)) focusId = id;
			if (!hadFocusInViewport) return;
			const activeNode = (document.activeElement as HTMLElement | null)?.closest<HTMLElement>(
				'[data-canvas-node]'
			);
			if (!activeNode || !viewportEl?.contains(activeNode)) focusNode(id);
		});
	}
	function switchMode(next: OrgCanvasMode) {
		mode = next;
		selectedId = undefined;
		focusId = undefined;
		searchQuery = '';
		void tick().then(() => fitView());
	}
	function handlePointerDown(event: PointerEvent) {
		if ((event.target as HTMLElement | null)?.closest('button, a, input')) return;
		dragging = true;
		dragStart = { x: event.clientX, y: event.clientY, panX, panY };
		(event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
	}
	function handlePointerMove(event: PointerEvent) {
		if (!dragging) return;
		panX = dragStart.panX + (event.clientX - dragStart.x);
		panY = dragStart.panY + (event.clientY - dragStart.y);
	}
	function handlePointerUp() {
		dragging = false;
	}
	function handleWheel(event: WheelEvent) {
		if (!event.ctrlKey && !event.metaKey) return;
		event.preventDefault();
		zoom = clampZoom(zoom + (event.deltaY < 0 ? 0.1 : -0.1));
	}
	function edgePath(e: { x1: number; y1: number; x2: number; y2: number }): string {
		const midY = e.y1 + (e.y2 - e.y1) * 0.5;
		return `M ${e.x1} ${e.y1} C ${e.x1} ${midY}, ${e.x2} ${midY}, ${e.x2} ${e.y2}`;
	}

	let hasFitted = false;

	$effect(() => {
		if (hasFitted || layout.nodes.length === 0) return;
		let cancelled = false;
		void tick().then(() => {
			if (cancelled || !viewportEl || hasFitted) return;
			hasFitted = true;
			fitView();
		});
		return () => {
			cancelled = true;
		};
	});
</script>

<div class="org-canvas-shell" data-testid="org-chart-canvas">
	<OrgCanvasBar
		{mode}
		bind:searchQuery
		bind:searchOpen
		{searchResults}
		{externalSessions}
		collapsedCount={collapsed.size}
		{inspectorOpen}
		onmode={switchMode}
		onjump={jumpTo}
		onexpandall={() => collapsed.clear()}
		onfit={fitView}
		ontoggleinspector={() => (inspectorOpen = !inspectorOpen)}
	/>

	<div class="org-stage-grid">
		<div
			bind:this={viewportEl}
			role="region"
			aria-label="Interactive organization chart canvas"
			class={['org-viewport', dragging && 'is-dragging']}
			onpointerdown={handlePointerDown}
			onpointermove={handlePointerMove}
			onpointerup={handlePointerUp}
			onpointercancel={handlePointerUp}
			onwheel={handleWheel}
		>
			{#if layout.nodes.length === 0}
				<div class="org-empty">
					<Users class="size-6 opacity-50" aria-hidden="true" />
					<p>No {mode === 'teams' ? 'teams' : 'members'} to display yet.</p>
				</div>
			{:else}
				<div
					class="org-world"
					style="width: {layout.width}px; height: {layout.height}px; transform: translate({panX}px, {panY}px) scale({zoom});"
				>
					<svg class="org-edges" width={layout.width} height={layout.height} aria-hidden="true">
						{#each layout.edges as edge (edge.id)}
							{@const isHot = hotIds.has(edge.fromId) && hotIds.has(edge.toId)}
							<path d={edgePath(edge)} class={['org-edge', isHot && 'is-hot']} fill="none" />
						{/each}
					</svg>

					{#each layout.nodes as node (node.data.id)}
						<CanvasNode
							{node}
							selected={node.data.id === effectiveSelectedId}
							hot={hotIds.has(node.data.id)}
							tabbable={node.data.id === focusableId}
							remote={node.data.employee
								? externalSessions?.[node.data.employee.id]?.lease_state
								: undefined}
							onselect={selectNode}
							ontoggle={toggleCollapse}
							onkeydown={handleNodeKeydown}
						/>
					{/each}
				</div>
			{/if}

			<OrgChartZoomDock
				{zoom}
				onReset={() => {
					zoom = 1;
					fitView();
				}}
				onZoomOut={() => (zoom = clampZoom(zoom - 0.15))}
				onZoomIn={() => (zoom = clampZoom(zoom + 0.15))}
				onFit={fitView}
			/>
		</div>

		{#if inspectorOpen && selectedData}
			<OrgChartInspector
				{selectedData}
				{parentItem}
				{directChildren}
				{teamMembers}
				{externalSessions}
				{canMove}
				onClose={() => (inspectorOpen = false)}
				onJumpTo={jumpTo}
				onAction={onaction}
			/>
		{/if}
	</div>
</div>

<style>
	.org-canvas-shell {
		display: flex;
		flex-direction: column;
		border: 1px solid var(--exec-border);
		border-radius: var(--exec-panel-radius, 12px);
		background: var(--exec-well);
		overflow: hidden;
	}
	.org-stage-grid {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		min-height: 520px;
		max-height: 70dvh;
	}
	@media (max-width: 900px) {
		.org-stage-grid {
			grid-template-columns: minmax(0, 1fr);
		}
	}
	.org-viewport {
		position: relative;
		overflow: hidden;
		min-height: 500px;
		cursor: grab;
		user-select: none;
		background-image: radial-gradient(var(--exec-border) 1px, transparent 1px);
		background-size: 20px 20px;
	}
	.org-viewport.is-dragging {
		cursor: grabbing;
	}
	.org-world {
		position: relative;
		transform-origin: 0 0;
	}
	.org-edges {
		position: absolute;
		inset: 0;
		pointer-events: none;
	}
	.org-edge {
		stroke: var(--exec-border-hi);
		stroke-width: 1.5;
	}
	.org-edge.is-hot {
		stroke: var(--tone-accent-hi);
		stroke-width: 2.25;
	}
	.org-empty {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 8px;
		height: 100%;
		color: var(--exec-muted);
		font-size: 0.875rem;
	}
</style>
