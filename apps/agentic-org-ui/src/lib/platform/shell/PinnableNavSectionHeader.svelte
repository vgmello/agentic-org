<!--
  @component
  Title of a sidebar nav section; a foldable section's title is a button that keeps focus.
-->
<script lang="ts">
	import ChevronRight from '@lucide/svelte/icons/chevron-right';

	let {
		label,
		foldable,
		open,
		bodyId,
		testId,
		onToggle
	}: {
		label: string;
		foldable: boolean;
		open: boolean;
		bodyId: string;
		testId: string;
		onToggle: () => void;
	} = $props();

	function toggle(event: MouseEvent) {
		// WebKit doesn't focus a button on click; keep focus on it as the section folds.
		(event.currentTarget as HTMLElement).focus();
		onToggle();
	}
</script>

{#if foldable}
	<button
		type="button"
		onclick={toggle}
		aria-expanded={open}
		aria-controls={bodyId}
		aria-label="{open ? 'Collapse' : 'Expand'} {label.toLowerCase()}"
		title="{open ? 'Collapse' : 'Expand'} {label}"
		data-testid="{testId}-toggle"
		class="exec-nav-label exec-nav-fold flex w-full items-center justify-between rounded-md px-2.5 pb-1.5 text-left"
	>
		<span>{label}</span>
		<ChevronRight
			class={[
				'size-3.5 shrink-0 transition-transform duration-150 motion-reduce:transition-none',
				open && 'rotate-90'
			]}
			aria-hidden="true"
		/>
	</button>
{:else}
	<div class="exec-nav-label px-2.5 pb-1.5">{label}</div>
{/if}

<style>
	.exec-nav-label {
		font-size: var(--exec-nav-label-size);
		line-height: 1.125rem;
		font-weight: 650;
		letter-spacing: var(--exec-nav-label-tracking);
		text-transform: uppercase;
		color: var(--exec-dim);
	}
	.exec-nav-fold:hover {
		color: var(--exec-ink);
	}
</style>
