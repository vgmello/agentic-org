<script lang="ts">
	import { Button } from '$lib/components/ui/button';
	import * as Dialog from '$lib/components/ui/dialog';

	let {
		open = $bindable(false),
		domain,
		busy = false,
		error,
		fallback,
		onconfirm
	}: {
		open?: boolean;
		domain: string;
		busy?: boolean;
		error?: string;
		fallback?: () => HTMLElement | null;
		onconfirm: () => void | Promise<void>;
	} = $props();

	async function handleConfirm() {
		if (busy) return;
		await onconfirm();
	}
</script>

<Dialog.Root bind:open>
	<Dialog.Content {fallback} class="sm:max-w-md" data-testid="disable-domain-dialog">
		<Dialog.Header>
			<Dialog.Title>Disable local domain for this HQ?</Dialog.Title>
			<Dialog.Description>
				This unregisters {#if domain}<span class="font-mono text-fg">{domain}</span>{:else}this HQ's
					local domain{/if} and switches only this HQ back to loopback HTTP without restarting HQ or asking
				for an administrator password.
			</Dialog.Description>
		</Dialog.Header>

		<div class="flex flex-col gap-2 text-sm/6 text-fg-secondary">
			{#if error}
				<div
					role="alert"
					data-testid="disable-domain-error"
					class="border-l-4 border-danger bg-danger-emphasis/10 p-3 text-sm/6 text-danger-text-strong"
				>
					<p>{error}</p>
				</div>
			{/if}
			<p>
				Other HQs on this machine keep their local HTTPS domains and continue running unaffected.
			</p>
			<p class="text-xs/5 text-fg-muted">
				To uninstall the shared machine router and remove OS trust settings across the whole
				machine, run <code class="font-mono text-fg">agentic-org domain uninstall-router</code>.
			</p>
		</div>

		<Dialog.Footer>
			<Button type="button" variant="outline" disabled={busy} onclick={() => (open = false)}>
				Cancel
			</Button>
			<Button
				type="button"
				variant="destructive"
				disabled={busy}
				onclick={handleConfirm}
				data-testid="confirm-disable-domain"
			>
				{busy ? 'Disabling…' : 'Disable local domain'}
			</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>
