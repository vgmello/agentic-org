<script lang="ts">
	import type { Snippet } from 'svelte';
	import AttachmentGallery from '$lib/components/attachments/AttachmentGallery.svelte';
	import type { AttachmentMeta } from '$lib/platform/http/attachments';

	let {
		why,
		attachments,
		highlighted
	}: {
		why?: string;
		attachments?: readonly AttachmentMeta[];
		highlighted: Snippet<[string]>;
	} = $props();
</script>

{#if why}
	<p class="triage-description">
		{@render highlighted(why)}
	</p>
{/if}
{#if attachments?.length}
	<AttachmentGallery {attachments} compact />
{/if}

<style>
	.triage-description {
		max-width: 75ch;
		color: var(--exec-body);
		overflow-wrap: anywhere;
	}
</style>
