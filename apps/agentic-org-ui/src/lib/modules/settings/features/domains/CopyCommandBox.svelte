<script lang="ts">
	import { onDestroy } from 'svelte';
	import Check from '@lucide/svelte/icons/check';
	import Copy from '@lucide/svelte/icons/copy';
	import AlertCircle from '@lucide/svelte/icons/alert-circle';
	import * as Tooltip from '$lib/components/ui/tooltip';

	let {
		value,
		label = 'Copy command',
		copiedAnnouncement = 'Copied to clipboard',
		testId = 'copy-command-box'
	}: {
		value: string;
		label?: string;
		copiedAnnouncement?: string;
		testId?: string;
	} = $props();

	let feedback = $state<'idle' | 'copied' | 'failed'>('idle');
	let announcement = $state('');
	let announceCount = 0;
	let resetTimer: ReturnType<typeof setTimeout> | undefined;
	let destroyed = false;

	function clearTimer() {
		if (resetTimer !== undefined) {
			clearTimeout(resetTimer);
			resetTimer = undefined;
		}
	}

	onDestroy(() => {
		destroyed = true;
		clearTimer();
	});

	async function copyValue() {
		clearTimer();
		announceCount++;
		// Trailing non-breaking space alternates so VoiceOver re-announces repeated copies.
		const suffix = announceCount % 2 === 0 ? '\u00A0' : '';
		try {
			if (!navigator.clipboard?.writeText) throw new Error('Clipboard unavailable');
			await navigator.clipboard.writeText(value);
			if (destroyed) return;
			feedback = 'copied';
			announcement = `${copiedAnnouncement}${suffix}`;
		} catch {
			if (destroyed) return;
			feedback = 'failed';
			announcement = `Copy failed${suffix}`;
		}
		resetTimer = setTimeout(() => {
			if (destroyed) return;
			feedback = 'idle';
			resetTimer = undefined;
		}, 2000);
	}

	const tooltipLabel = $derived(
		feedback === 'copied' ? 'Copied' : feedback === 'failed' ? 'Copy failed' : label
	);
</script>

<div
	class="flex items-center justify-between gap-2 rounded-md bg-surface-sunken px-3 py-2 outline-1 -outline-offset-1 outline-line"
	data-testid={testId}
>
	<code
		class="min-w-0 flex-1 overflow-x-auto font-mono text-xs/5 text-fg select-all"
		data-testid="{testId}-value">{value}</code
	>

	<Tooltip.Provider delayDuration={150}>
		<Tooltip.Root>
			<Tooltip.Trigger>
				{#snippet child({ props })}
					<button
						{...props}
						type="button"
						aria-label={label}
						onclick={copyValue}
						data-testid="{testId}-button"
						class="inline-flex size-8 shrink-0 items-center justify-center rounded-md text-fg-muted transition-colors hover:bg-surface-raised hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus motion-reduce:transition-none [@media(pointer:coarse)]:size-11 [@media(width<=720px)]:size-11"
					>
						{#if feedback === 'copied'}
							<Check class="size-4 text-success-text" aria-hidden="true" />
						{:else if feedback === 'failed'}
							<AlertCircle class="size-4 text-danger-text" aria-hidden="true" />
						{:else}
							<Copy class="size-4" aria-hidden="true" />
						{/if}
					</button>
				{/snippet}
			</Tooltip.Trigger>
			<Tooltip.Content>{tooltipLabel}</Tooltip.Content>
		</Tooltip.Root>
	</Tooltip.Provider>

	<span role="status" aria-live="polite" class="sr-only">{announcement}</span>
</div>
