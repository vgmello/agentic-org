<script lang="ts">
	import Callout from '$lib/components/Callout.svelte';
	import { Button } from '$lib/components/ui/button';
	import type { MessageLinkStatus } from './chat-location.svelte';

	let { status, onRetry }: { status: MessageLinkStatus; onRetry: () => void } = $props();
</script>

<Callout role="status" data-testid="chat-message-link" class="mx-4 mb-3">
	{#if status === 'opening'}
		Opening message…
	{:else if status === 'missing'}
		This message is unavailable.
	{:else}
		<div class="flex flex-wrap items-center justify-between gap-2">
			<p>Could not open this message.</p>
			<Button type="button" variant="outline" size="sm" onclick={onRetry}>Retry</Button>
		</div>
	{/if}
</Callout>
