<script lang="ts">
	import type { AskOption } from '$lib/platform/http/ask-questions';
	let {
		choices,
		disabled,
		onchoose
	}: { choices: AskOption[]; disabled: boolean; onchoose: (id: string) => void } = $props();
	const cards = $derived(choices.some((choice) => Boolean(choice.description)));
</script>

<div class={cards ? 'grid w-full gap-2' : 'flex flex-wrap gap-2'}>
	{#each choices as choice (choice.id)}
		<button
			type="button"
			{disabled}
			onclick={() => onchoose(choice.id)}
			class={[
				'choice cursor-pointer rounded-md focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus disabled:cursor-not-allowed disabled:opacity-60 [@media(pointer:coarse)]:min-h-11 [@media(width<=640px)]:min-h-11',
				cards ? 'flex flex-col items-start gap-1 px-3 py-2.5 text-left' : 'min-h-9 px-3 text-sm'
			]}
		>
			<span class="font-semibold"
				>{choice.label}{#if choice.is_default}<span class="ml-2 text-xs font-normal text-fg-muted"
						>Recommended</span
					>{/if}</span
			>
			{#if choice.description}<span class="text-[13px] text-fg-muted">{choice.description}</span
				>{/if}
		</button>
	{/each}
</div>

<style>
	.choice {
		background: var(--hover);
		border: 1px solid var(--line2);
	}
	.choice:hover:not(:disabled) {
		border-color: var(--exec-accent-ink);
	}
</style>
