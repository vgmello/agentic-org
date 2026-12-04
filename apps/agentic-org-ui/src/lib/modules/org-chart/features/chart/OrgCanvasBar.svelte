<script lang="ts">
	import { tick } from 'svelte';
	import Maximize2 from '@lucide/svelte/icons/maximize-2';
	import Search from '@lucide/svelte/icons/search';
	import Avatar from '$lib/components/Avatar.svelte';
	import type { ExternalSessionSummary } from '$lib/proto';
	import type { CanvasNodeData, OrgCanvasMode } from '../../canvas-layout';

	let {
		mode,
		searchQuery = $bindable(),
		searchOpen = $bindable(),
		searchResults,
		externalSessions,
		collapsedCount,
		inspectorOpen,
		onmode,
		onjump,
		onexpandall,
		onfit,
		ontoggleinspector
	}: {
		mode: OrgCanvasMode;
		searchQuery: string;
		searchOpen: boolean;
		searchResults: CanvasNodeData[];
		externalSessions?: Readonly<Record<string, ExternalSessionSummary>>;
		collapsedCount: number;
		inspectorOpen: boolean;
		onmode: (mode: OrgCanvasMode) => void;
		onjump: (id: string) => void;
		onexpandall: () => void;
		onfit: () => void;
		ontoggleinspector: () => void;
	} = $props();

	let fitBtnEl = $state<HTMLButtonElement | null>(null);

	function handleExpandAll() {
		onexpandall();
		void tick().then(() => fitBtnEl?.focus());
	}
</script>

<div class="org-canvas-bar">
	<div class="org-mode-seg" role="group" aria-label="Org chart view">
		<button
			type="button"
			aria-pressed={mode === 'teams'}
			onclick={() => onmode('teams')}
			class={['org-seg-btn', mode === 'teams' && 'is-on']}
		>
			Teams
		</button>
		<button
			type="button"
			aria-pressed={mode === 'people'}
			onclick={() => onmode('people')}
			class={['org-seg-btn', mode === 'people' && 'is-on']}
		>
			People
		</button>
	</div>

	<div class="org-search-wrap">
		<Search class="org-search-ico size-3.5" aria-hidden="true" />
		<input
			type="search"
			value={searchQuery}
			oninput={(e) => {
				searchQuery = e.currentTarget.value;
				searchOpen = true;
			}}
			onfocus={() => (searchOpen = true)}
			onkeydown={(e) => {
				if (e.key === 'Escape') {
					searchOpen = false;
					searchQuery = '';
				} else if (e.key === 'Enter' && searchResults[0]) {
					onjump(searchResults[0].id);
				}
			}}
			placeholder={mode === 'teams' ? 'Jump to team…' : 'Jump to person or agent…'}
			aria-label={mode === 'teams' ? 'Jump to team' : 'Jump to person or agent'}
			class="org-search-input"
		/>
		{#if searchOpen && searchResults.length > 0}
			<ul class="org-search-pop" role="listbox" aria-label="Matching nodes">
				{#each searchResults as hit (hit.id)}
					<li>
						<button type="button" onclick={() => onjump(hit.id)} class="org-search-hit">
							<Avatar
								name={hit.avatarName}
								size="sm"
								remote={hit.employee ? externalSessions?.[hit.employee.id]?.lease_state : undefined}
							/>
							<span class="min-w-0 flex-1 truncate">
								<strong class="block truncate text-xs text-[var(--exec-ink)]">{hit.title}</strong>
								<span class="block truncate text-[11px] text-[var(--exec-muted)]"
									>{hit.subtitle}</span
								>
							</span>
						</button>
					</li>
				{/each}
			</ul>
		{/if}
	</div>

	<div class="org-bar-actions">
		{#if collapsedCount > 0}
			<button type="button" onclick={handleExpandAll} class="org-bar-btn"> Expand all </button>
		{/if}
		<button bind:this={fitBtnEl} type="button" onclick={onfit} class="org-bar-btn">
			<Maximize2 class="size-3.5" aria-hidden="true" />
			<span>Fit view</span>
		</button>
		<button
			type="button"
			onclick={ontoggleinspector}
			aria-pressed={inspectorOpen}
			class="org-bar-btn"
		>
			{inspectorOpen ? 'Hide inspector' : 'Inspector'}
		</button>
	</div>
</div>

<style>
	.org-canvas-bar {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 10px;
		padding: 10px 14px;
		border-bottom: 1px solid var(--exec-border);
		background: var(--exec-surface);
	}
	.org-mode-seg {
		display: inline-flex;
		padding: 2px;
		border-radius: var(--exec-ctrl-radius, 8px);
		background: var(--exec-well);
		box-shadow: inset 0 0 0 1px var(--exec-border);
	}
	.org-seg-btn {
		padding: 4px 12px;
		border-radius: calc(var(--exec-ctrl-radius, 8px) - 2px);
		font-size: 0.75rem;
		font-weight: 600;
		color: var(--exec-muted);
		cursor: pointer;
	}
	.org-seg-btn.is-on {
		background: var(--exec-accent-soft);
		color: var(--exec-ink);
		box-shadow: inset 0 0 0 1px var(--exec-accent-ring);
	}
	.org-search-wrap {
		position: relative;
		display: flex;
		align-items: center;
		gap: 6px;
		flex: 1 1 200px;
		max-width: 280px;
		padding: 0 10px;
		min-height: 32px;
		border-radius: var(--exec-ctrl-radius, 8px);
		background: var(--exec-well);
		box-shadow: inset 0 0 0 1px var(--exec-border);
	}
	.org-search-wrap :global(.org-search-ico) {
		color: var(--exec-muted);
		flex: none;
	}
	.org-search-input {
		flex: 1 1 auto;
		min-width: 0;
		border: 0;
		background: transparent;
		color: var(--exec-ink);
		font-size: 0.8125rem;
		outline: none;
	}
	.org-search-pop {
		position: absolute;
		top: calc(100% + 4px);
		left: 0;
		right: 0;
		z-index: 30;
		padding: 4px;
		border-radius: var(--exec-ctrl-radius, 8px);
		background: var(--exec-surface);
		box-shadow:
			inset 0 0 0 1px var(--exec-border-hi),
			var(--tooltip-shadow);
	}
	.org-search-hit {
		display: flex;
		align-items: center;
		gap: 8px;
		width: 100%;
		padding: 6px 8px;
		border-radius: 6px;
		text-align: left;
		cursor: pointer;
	}
	.org-search-hit:hover {
		background: var(--exec-accent-soft);
	}
	.org-bar-actions {
		display: flex;
		align-items: center;
		gap: 6px;
		margin-inline-start: auto;
	}
	.org-bar-btn {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		min-height: 32px;
		padding: 0 10px;
		border-radius: var(--exec-ctrl-radius, 8px);
		background: var(--exec-btn-outline-bg);
		color: var(--exec-btn-outline-ink);
		box-shadow: inset 0 0 0 1px var(--exec-btn-outline-ring);
		font-size: 0.75rem;
		font-weight: 600;
		cursor: pointer;
	}
	.org-bar-btn:hover {
		background: var(--exec-btn-outline-bg-hover);
		color: var(--exec-btn-outline-ink-hover);
	}
	.org-search-wrap:focus-within,
	.org-seg-btn:focus-visible,
	.org-bar-btn:focus-visible,
	.org-search-hit:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
</style>
