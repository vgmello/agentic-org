<!--
  @component
  One node of the interactive canvas: a card that selects it, and a pill that collapses or expands what is under it.
  Only the node in the roving tab stop (`tabbable`) is in the Tab order; the canvas moves it with the arrow keys.
-->
<script lang="ts">
	import Avatar from '$lib/components/Avatar.svelte';
	import type { LeaseState } from '$lib/proto';
	import type { PositionedNode } from '../../canvas-layout';

	let {
		node,
		selected,
		hot,
		tabbable,
		remote,
		onselect,
		ontoggle,
		onkeydown
	}: {
		node: PositionedNode;
		selected: boolean;
		hot: boolean;
		tabbable: boolean;
		remote?: LeaseState;
		onselect: (id: string) => void;
		ontoggle: (id: string, event: MouseEvent) => void;
		onkeydown: (id: string, event: KeyboardEvent) => void;
	} = $props();
</script>

<div
	class={['org-node-wrap', selected && 'is-selected', hot && 'is-hot']}
	style="left: {node.x}px; top: {node.y}px; width: {node.w}px; height: {node.h}px;"
>
	<button
		type="button"
		data-canvas-node={node.data.id}
		tabindex={tabbable ? 0 : -1}
		onclick={() => onselect(node.data.id)}
		onkeydown={(e) => onkeydown(node.data.id, e)}
		aria-pressed={selected}
		aria-expanded={node.data.childCount > 0 ? !node.collapsed : undefined}
		data-remote-tip={remote && node.data.employee ? node.data.employee.id : undefined}
		class="org-node-card"
	>
		<div class="org-node-head">
			<Avatar name={node.data.avatarName} size="sm" {remote} />
			<span class="min-w-0 flex-1">
				<span class="org-node-title block truncate">{node.data.title}</span>
				<span class="org-node-sub block truncate">{node.data.subtitle}</span>
			</span>
			{#if node.data.badge}
				<span class={['org-node-badge', `tone-${node.data.badgeTone ?? 'muted'}`]}>
					{node.data.badge}
				</span>
			{/if}
		</div>
		<div class="org-node-meta truncate">{node.data.meta}</div>
	</button>

	{#if node.data.childCount > 0}
		<!-- Not a tab stop: the keyboard opens and closes a node with + and - on the node itself. -->
		<button
			type="button"
			tabindex="-1"
			onclick={(e) => ontoggle(node.data.id, e)}
			aria-label={node.collapsed
				? `Expand ${node.hiddenCount} under ${node.data.title}`
				: `Collapse under ${node.data.title}`}
			class="org-collapse-pill"
		>
			{node.collapsed ? `+${node.hiddenCount}` : '−'}
		</button>
	{/if}
</div>

<style>
	.org-node-wrap {
		position: absolute;
	}
	.org-node-card {
		display: flex;
		flex-direction: column;
		justify-content: space-between;
		width: 100%;
		height: 100%;
		padding: 10px 12px;
		border-radius: var(--exec-inset-radius, 10px);
		background: var(--exec-surface);
		box-shadow: inset 0 0 0 1px var(--exec-border-hi);
		text-align: left;
		cursor: pointer;
		transition:
			box-shadow 120ms ease,
			background-color 120ms ease;
	}
	.org-node-card:hover {
		background: var(--exec-surface-hi);
	}
	.org-node-wrap.is-hot .org-node-card {
		box-shadow: inset 0 0 0 1.5px var(--exec-accent-ring);
	}
	.org-node-wrap.is-selected .org-node-card {
		background: var(--exec-surface-hi);
		box-shadow:
			inset 0 0 0 2px var(--tone-accent-hi),
			0 8px 20px -10px var(--side-panel-scrim);
	}
	.org-node-head {
		display: flex;
		align-items: center;
		gap: 8px;
		min-width: 0;
	}
	.org-node-title {
		font-size: 0.8125rem;
		font-weight: 600;
		color: var(--exec-ink);
	}
	.org-node-sub {
		font-size: 0.72rem;
		color: var(--exec-muted);
	}
	.org-node-meta {
		font-size: 0.72rem;
		color: var(--exec-muted);
		padding-top: 4px;
		border-top: 1px solid var(--exec-border);
	}
	.org-node-badge {
		flex: none;
		padding: 1px 6px;
		border-radius: 999px;
		font-size: 0.65rem;
		font-weight: 600;
	}
	.org-node-badge.tone-accent {
		background: var(--tone-accent-bg);
		color: var(--tone-accent-ink);
	}
	.org-node-badge.tone-ok {
		background: var(--tone-ok-bg);
		color: var(--tone-ok-ink);
	}
	.org-node-badge.tone-muted {
		background: var(--exec-well);
		color: var(--exec-muted);
	}
	.org-collapse-pill {
		position: absolute;
		left: 50%;
		bottom: -11px;
		transform: translateX(-50%);
		min-width: 24px;
		height: 20px;
		padding: 0 6px;
		border-radius: 999px;
		background: var(--exec-surface);
		color: var(--exec-ink);
		box-shadow: inset 0 0 0 1px var(--exec-border-hi);
		font-size: 0.6875rem;
		font-weight: 600;
		cursor: pointer;
	}
	.org-collapse-pill:hover {
		background: var(--exec-accent-soft);
		color: var(--exec-accent-ink);
	}
	.org-node-card:focus-visible,
	.org-collapse-pill:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	@media (prefers-reduced-motion: reduce) {
		.org-node-card {
			transition: none;
		}
	}
</style>
