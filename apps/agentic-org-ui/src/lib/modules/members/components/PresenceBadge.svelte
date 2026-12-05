<!--
  @component
  One presence signal (our-org-in-the-app §5): a shape and a word, never colour alone. Only a reported Working
  dot pulses; reduced motion stops it. Unknown is shown only where the caller asks (an agent's header).
-->
<script lang="ts">
	import StatusPill from '$lib/components/StatusPill.svelte';
	import { PRESENCE, presenceLabel } from '../present';
	import { presenceColor } from '$lib/platform/workspace/presence';
	import type { Presence } from '../types';

	let { presence, class: className = '' }: { presence: Presence; class?: string } = $props();
	const tone = $derived(PRESENCE[presence.id].tone);
	const accentPill =
		'bg-[var(--tone-accent-bg)] text-[var(--tone-accent-ink)] shadow-[inset_0_0_0_1px_var(--tone-accent-ring)]';
	const pill = {
		warn: 't-amber',
		bad: 't-red',
		accent: accentPill,
		ok: 't-green',
		muted: 'bg-quiet/10 text-fg-secondary ring-quiet/20'
	} as const;
	const color = $derived(presenceColor(presence.id));
</script>

<StatusPill
	label={presenceLabel(presence)}
	class="{pill[tone]} {className}"
	data-presence={presence.id}
>
	{#snippet icon()}
		{#if presence.id === 'paused'}
			<svg viewBox="0 0 16 16" class="size-4" style:fill={color} aria-hidden="true"
				><rect x="4" y="3" width="3" height="10" rx="1" /><rect
					x="9"
					y="3"
					width="3"
					height="10"
					rx="1"
				/></svg
			>
		{:else if presence.id === 'needs_you'}
			<svg viewBox="0 0 16 16" class="size-4" style:fill={color} aria-hidden="true"
				><path
					fill-rule="evenodd"
					d="M15 8A7 7 0 1 1 1 8a7 7 0 0 1 14 0ZM8 4a.75.75 0 0 1 .75.75v3.5a.75.75 0 0 1-1.5 0v-3.5A.75.75 0 0 1 8 4Zm0 8a1 1 0 1 0 0-2 1 1 0 0 0 0 2Z"
					clip-rule="evenodd"
				/></svg
			>
		{:else if presence.id === 'waiting_answer'}
			<svg viewBox="0 0 16 16" class="size-4" style:fill={color} aria-hidden="true"
				><path
					fill-rule="evenodd"
					d="M1 8a7 7 0 1 1 14 0A7 7 0 0 1 1 8Zm7.75-4.25a.75.75 0 0 0-1.5 0V8c0 .414.336.75.75.75h3.25a.75.75 0 0 0 0-1.5h-2.5v-3.5Z"
					clip-rule="evenodd"
				/></svg
			>
		{:else if presence.id === 'unknown'}
			<svg viewBox="0 0 16 16" class="size-4" style:fill={color} aria-hidden="true"
				><path
					fill-rule="evenodd"
					d="M15 8A7 7 0 1 1 1 8a7 7 0 0 1 14 0Zm-6 3.5a1 1 0 1 1-2 0 1 1 0 0 1 2 0ZM7.293 5.293a1 1 0 1 1 .99 1.667c-.459.134-1.033.566-1.033 1.29v.25a.75.75 0 1 0 1.5 0v-.115a2.5 2.5 0 1 0-2.518-4.153.75.75 0 1 0 1.061 1.06Z"
					clip-rule="evenodd"
				/></svg
			>
		{:else}
			<svg
				viewBox="0 0 6 6"
				class="size-1.5 {presence.id === 'working' ? 'motion-safe:animate-pulse' : ''}"
				style:fill={color}
				aria-hidden="true"><circle cx="3" cy="3" r="3" /></svg
			>
		{/if}
	{/snippet}
</StatusPill>
