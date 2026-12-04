<script lang="ts">
	import type { Snippet } from 'svelte';
	import SafeMarkdown from '$lib/components/SafeMarkdown.svelte';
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
	<div class="triage-description">
		<SafeMarkdown body={why} {highlighted} />
	</div>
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
