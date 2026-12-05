<script lang="ts">
	import { Button } from '$lib/components/ui/button';
	import type { MessageLinkStatus } from './chat-location.svelte';
	import ChatMessageLinkNotice from './ChatMessageLinkNotice.svelte';

	let {
		linkStatus,
		loadError,
		onRetryLink,
		onRetryLoad
	}: {
		linkStatus?: MessageLinkStatus;
		loadError?: string;
		onRetryLink: () => void;
		onRetryLoad: () => void;
	} = $props();
</script>

{#if linkStatus}
	<ChatMessageLinkNotice status={linkStatus} onRetry={onRetryLink} />
{:else if loadError}
	<div class="m-8 space-y-3">
		<p class="text-sm/6 text-danger" role="alert">{loadError}</p>
		<Button type="button" size="sm" variant="outline" data-testid="chat-retry" onclick={onRetryLoad}
			>Retry</Button
		>
	</div>
{:else}
	<p class="m-8 text-sm/6 text-fg-muted" role="status">Loading chat…</p>
{/if}
