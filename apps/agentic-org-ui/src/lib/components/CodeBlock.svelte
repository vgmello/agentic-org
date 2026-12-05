<!--
  @component
  Safe fenced code block with an optional language badge and an accessible top-right Copy button
  (Lucide Copy -> Check feedback for ~1.5s, Bits UI Tooltip, polite live announcement, zero @html).
-->
<script lang="ts">
	import { onDestroy, type Snippet } from 'svelte';
	import Check from '@lucide/svelte/icons/check';
	import Copy from '@lucide/svelte/icons/copy';
	import * as Tooltip from '$lib/components/ui/tooltip';
	import { cn } from '$lib/utils.js';
	import { createCopyController, type CopyFeedback } from './code-copy';

	let {
		code,
		lang,
		preClass,
		children
	}: {
		code: string;
		lang?: string;
		preClass?: string;
		children?: Snippet;
	} = $props();

	let feedback = $state<CopyFeedback>('idle');
	let announcement = $state('');

	const controller = createCopyController({
		onChange(next) {
			feedback = next.feedback;
			announcement = next.announcement;
		}
	});

	onDestroy(() => controller.dispose());

	const tooltipLabel = $derived(
		feedback === 'copied' ? 'Copied' : feedback === 'failed' ? 'Copy failed' : 'Copy code'
	);
</script>

{#snippet copyButton()}
	<Tooltip.Provider delayDuration={150} ignoreNonKeyboardFocus>
		<Tooltip.Root>
			<Tooltip.Trigger>
				{#snippet child({ props })}
					<button
						{...props}
						type="button"
						aria-label="Copy code"
						data-testid="code-block-copy"
						data-copy-state={feedback}
						onclick={() => void controller.copy(code)}
						class={cn(
							'inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md bg-surface-raised/90 text-fg-secondary ring-1 ring-line-subtle transition-colors hover:bg-surface-overlay hover:text-fg hover:ring-line focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus motion-reduce:transition-none [@media(pointer:coarse)]:size-9',
							feedback === 'copied' && 'text-success-text',
							feedback === 'failed' && 'text-danger-text'
						)}
					>
						{#if feedback === 'copied'}
							<Check class="size-3.5" aria-hidden="true" />
						{:else}
							<Copy class="size-3.5" aria-hidden="true" />
						{/if}
					</button>
				{/snippet}
			</Tooltip.Trigger>
			<Tooltip.Content side="top" collisionPadding={8}>{tooltipLabel}</Tooltip.Content>
		</Tooltip.Root>
	</Tooltip.Provider>
{/snippet}

<div
	class="group/code relative rounded-md border border-line-subtle bg-surface-sunken"
	data-testid="code-block"
>
	{#if lang}
		<div class="flex items-center justify-between gap-2 border-b border-line-subtle px-3 py-1">
			<span
				class="font-mono text-[11px]/4 font-medium text-fg-secondary select-none"
				data-testid="code-block-lang">{lang}</span
			>
			{@render copyButton()}
		</div>
	{:else}
		<div class="absolute top-1.5 right-1.5 z-10">
			{@render copyButton()}
		</div>
	{/if}
	<pre
		data-lang={lang}
		class={cn(
			'overflow-x-auto p-3 font-mono text-xs/5 text-fg-bright',
			!lang && 'min-h-11 pr-11 [@media(pointer:coarse)]:pr-12',
			preClass
		)}><code
			>{#if children}{@render children()}{:else}{code}{/if}</code
		></pre>
	<span role="status" aria-live="polite" class="sr-only" data-testid="code-block-status"
		>{announcement}</span
	>
</div>
