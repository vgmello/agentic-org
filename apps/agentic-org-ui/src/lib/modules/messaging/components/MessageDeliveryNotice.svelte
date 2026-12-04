<script lang="ts">
	let {
		delivery,
		queued = false,
		oncheck,
		onretry,
		ondismiss
	}: {
		delivery?: {
			status: 'sending' | 'failed' | 'unknown' | 'checking' | 'delivered';
			error?: string;
		};
		queued?: boolean;
		oncheck?: (button: HTMLButtonElement) => void;
		onretry?: (button: HTMLButtonElement) => void;
		ondismiss?: () => void;
	} = $props();
</script>

{#if delivery?.status === 'checking'}
	<p class="mt-1 text-xs/5 text-fg-muted" data-testid="checking">Checking status…</p>
{:else if queued}
	<p class="mt-1 text-xs/5 text-fg-muted" data-testid="queued">Queued for HQ…</p>
{:else if delivery?.status === 'unknown'}
	<p class="mt-1 text-xs/5 text-warning-text-strong" role="alert" data-testid="not-confirmed">
		Delivery not confirmed
		<button
			type="button"
			class="font-semibold underline"
			onclick={(event) => oncheck?.(event.currentTarget)}>Check status</button
		>
	</p>
{:else if delivery?.status === 'failed'}
	<p
		class="mt-1 text-xs/5 text-fg-muted"
		role="alert"
		title={delivery.error}
		data-testid="not-delivered"
	>
		Couldn't deliver this message ·
		<button
			type="button"
			class="font-semibold text-fg underline hover:text-brand-text"
			onclick={(event) => onretry?.(event.currentTarget)}>Retry</button
		>
		·
		<button type="button" class="underline hover:text-fg" onclick={ondismiss}>Dismiss</button>
	</p>
{/if}
