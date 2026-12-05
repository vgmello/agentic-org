<!--
  @component
  Footer controls for Chat Composer: shortcut hints, Attach button, Enter-sends toggle,
  thread "Also send to" toggle, and Send button.
-->
<script lang="ts">
	import HeroIcon from '$lib/components/HeroIcon.svelte';
	import SendHorizontal from '@lucide/svelte/icons/send-horizontal';
	import { Button } from '$lib/components/ui/button';

	let {
		allowCommands = true,
		enterSends,
		alsoIn,
		alsoInChannel = $bindable(false),
		canSend,
		attachButton = $bindable<HTMLButtonElement | undefined>(),
		onAttach,
		onEnterSendsChange,
		onSend
	}: {
		allowCommands?: boolean;
		enterSends: boolean;
		alsoIn?: string;
		alsoInChannel?: boolean;
		canSend: boolean;
		attachButton?: HTMLButtonElement;
		onAttach: () => void;
		onEnterSendsChange: (on: boolean) => void;
		onSend: () => void;
	} = $props();

	const attachmentFocus =
		'focus-visible:outline-solid focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus';
</script>

<div class="mt-2 flex flex-wrap items-center justify-between gap-2">
	<div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs/5 text-fg-muted">
		<span
			><kbd class="font-mono">@</kbd> mention · <kbd class="font-mono">#</kbd>
			channel{#if allowCommands}
				&nbsp;· <kbd class="font-mono">/</kbd> command{/if}</span
		>
		<button
			type="button"
			bind:this={attachButton}
			class="inline-flex items-center gap-x-1 hover:text-fg {attachmentFocus}"
			onclick={onAttach}
			><HeroIcon class="text-current" variant="mini" name="paper-clip" /> Attach</button
		>
		<label class="inline-flex items-center gap-x-1"
			><input
				type="checkbox"
				checked={enterSends}
				onchange={(e) => onEnterSendsChange(e.currentTarget.checked)}
				class="accent-primary"
			/> Enter sends</label
		>
		{#if alsoIn}<label class="inline-flex items-center gap-x-1 text-fg-secondary"
				><input type="checkbox" bind:checked={alsoInChannel} class="accent-primary" /> Also send to {alsoIn}</label
			>{/if}
	</div>
	<Button
		type="button"
		size="sm"
		class="min-h-9 max-[639px]:min-h-11 [@media(pointer:coarse)]:min-h-11"
		disabled={!canSend}
		onclick={onSend}
		><SendHorizontal aria-hidden="true" /> Send<span class="sr-only">
			({enterSends ? 'Enter' : '⌘ Enter'})</span
		></Button
	>
</div>
