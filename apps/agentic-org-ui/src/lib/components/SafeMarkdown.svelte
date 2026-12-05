<script lang="ts">
	import { markdown, type Inline } from '$lib/platform/markdown';
	import type { Snippet } from 'svelte';

	let { body, highlighted }: { body: string; highlighted?: Snippet<[string]> } = $props();
	const blocks = $derived(markdown(body));
</script>

{#snippet leaf(value: string)}
	{#if highlighted}{@render highlighted(value)}{:else}{value}{/if}
{/snippet}

{#snippet inline(items: Inline[])}
	{#each items as part, index (index)}
		{#if part.t === 'bold'}<strong>{@render inline(part.children)}</strong>
		{:else if part.t === 'italic'}<em>{@render inline(part.children)}</em>
		{:else if part.t === 'code'}<code>{@render leaf(part.text)}</code>
		{:else if part.t === 'link'}<a
				href={part.href}
				target="_blank"
				rel="external noopener noreferrer"
				class="underline">{@render leaf(part.text)}</a
			>{#if part.host}{' (opens ' + part.host + ')'}{/if}
		{:else if part.t === 'chip'}{@render leaf(part.ref)}
		{:else if part.t === 'mention'}{@render leaf('@' + part.handle)}
		{:else if part.t === 'channel'}{@render leaf('#' + part.name)}
		{:else if part.t === 'att_ref'}{@render leaf('[' + part.label + ']')}
		{:else}{@render leaf(part.text)}{/if}
	{/each}
{/snippet}

<div class="space-y-2 [overflow-wrap:anywhere]">
	{#each blocks as block, index (index)}
		{#if block.t === 'p'}<p class="whitespace-pre-wrap">{@render inline(block.inline)}</p>
		{:else if block.t === 'h'}<svelte:element
				this={`h${block.level + 2}`}
				data-md-heading={block.level}
				class={block.level === 1
					? 'pt-1 text-base/6 font-semibold tracking-tight text-fg first:pt-0'
					: block.level === 2
						? 'pt-1 text-sm/6 font-semibold text-fg first:pt-0'
						: block.level === 3
							? 'pt-0.5 text-sm/5 font-semibold text-fg first:pt-0'
							: 'pt-0.5 text-xs/5 font-semibold text-fg-secondary first:pt-0'}
			>
				{@render inline(block.inline)}
			</svelte:element>
		{:else if block.t === 'quote'}<blockquote
				class="border-l-2 border-line pl-3 whitespace-pre-wrap"
			>
				{@render inline(block.inline)}
			</blockquote>
		{:else if block.t === 'ul'}<ul class="list-disc pl-5">
				{#each block.items as item, row (row)}<li>{@render inline(item)}</li>{/each}
			</ul>
		{:else if block.t === 'ol'}<ol class="list-decimal pl-5">
				{#each block.items as item, row (row)}<li>{@render inline(item)}</li>{/each}
			</ol>
		{:else if block.t === 'hr'}<hr class="border-line-subtle" />
		{:else}<pre class="overflow-auto" data-lang={block.lang}><code>{@render leaf(block.text)}</code
				></pre>{/if}
	{/each}
</div>
