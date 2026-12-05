<!--
  @component
  Fallback filename-only attachment cards rendered while a message is pending delivery or lacks canonical metadata.
-->
<script lang="ts">
	import FileText from '@lucide/svelte/icons/file-text';
	import { mimeBadgeLabel } from '$lib/components/attachments/model';
	import type { AttachmentMeta } from '$lib/platform/http/attachments';

	let {
		attachments,
		meta
	}: {
		attachments: readonly string[];
		meta?: readonly AttachmentMeta[];
	} = $props();
</script>

<ul class="mt-2 flex flex-wrap gap-2.5" aria-label="Attachments">
	{#each attachments as a, i (meta?.[i]?.id ?? `${a}-${i}`)}
		<li
			class="flex min-h-28 w-full max-w-[min(13.5rem,100%)] flex-col justify-between gap-3 rounded-xl border border-line bg-surface-raised p-3.5 text-fg-body sm:w-[min(13rem,100%)]"
		>
			<span
				class="inline-flex size-11 shrink-0 items-center justify-center rounded-lg bg-surface-overlay text-fg-secondary ring-1 ring-inset ring-line-subtle"
				aria-hidden="true"
			>
				<FileText class="size-6" />
			</span>
			<span class="flex min-w-0 flex-col gap-1.5">
				<span
					class="line-clamp-2 text-sm/5 font-semibold text-fg [overflow-wrap:anywhere]"
					title={a}>{a}</span
				>
				<span
					class="w-fit rounded bg-surface-overlay px-1.5 py-0.5 font-mono text-[11px]/4 font-medium text-fg-secondary"
				>
					{mimeBadgeLabel('', a)}
				</span>
			</span>
		</li>
	{/each}
</ul>
