<script lang="ts">
	import Sparkles from '@lucide/svelte/icons/sparkles';
	import { DialogDescription, DialogHeader, DialogTitle } from '$lib/components/ui/dialog';
	import type { TaskType } from '../../types';

	let {
		dialogHeading,
		contextLabel,
		type,
		disabled,
		onask
	}: {
		dialogHeading: string;
		contextLabel?: string;
		type: TaskType;
		disabled: boolean;
		onask?: () => void;
	} = $props();
</script>

<DialogHeader>
	<div class="flex items-start justify-between gap-3 pr-6">
		<DialogTitle text={dialogHeading} />
		{#if onask}
			<button
				type="button"
				onclick={onask}
				{disabled}
				class="work-composer-tess-btn inline-flex shrink-0 items-center gap-1.5 rounded-md px-2.5 py-1 text-xs/5 font-medium"
				data-testid="composer-ask-tess"
			>
				<Sparkles class="size-3.5" aria-hidden="true" />
				<span>Ask Tess</span>
			</button>
		{/if}
	</div>
	<DialogDescription>
		{#if contextLabel}
			{contextLabel}
		{:else if type === 'bug'}
			Capture what happened with an accountable team. Severity can stay Not set.
		{:else if type === 'request'}
			Capture what you need and optionally route it to a team or employee to scope.
		{:else}
			Every task has one accountable team and an optional project, assigned team and assignee.
		{/if}
	</DialogDescription>
</DialogHeader>

<style>
	.work-composer-tess-btn {
		border: 1px solid var(--exec-border-hi, var(--line-strong));
		background: var(--exec-well, var(--surface-raised));
		color: var(--exec-body, var(--fg-secondary));
		cursor: pointer;
	}
	.work-composer-tess-btn:hover {
		background: var(--exec-surface-hi, var(--surface-overlay));
		color: var(--exec-ink, var(--fg));
	}
</style>
