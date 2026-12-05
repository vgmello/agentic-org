<!--
  @component
  Initials for an agent or a person (app-shell-ux §6a): one round shape for both; the kind is the word
  Agent or Person elsewhere in the row, never the avatar's shape or a robot glyph. Decorative: the name is
  always written beside it. Sizes: sm 24 px (10 px decorative initials), md 36 px, lg 48 px.
  When `remote` is provided (`active` | `expiring` | `expired`), renders a subtle bottom-left PC monitor
  badge (amber tint on `expiring`/`expired`) without overlapping presence dots or sparkles.
  Usage: <Avatar name={member.name} size="md" remote={leaseState} />
-->
<script lang="ts">
	import Monitor from '@lucide/svelte/icons/monitor';
	import { initialsOf } from '$lib/format';
	import type { LeaseState } from '$lib/proto';

	let {
		name,
		size = 'md',
		remote,
		class: className = ''
	}: { name: string; size?: 'sm' | 'md' | 'lg'; remote?: LeaseState; class?: string } = $props();
	const sizes = { sm: 'size-6 text-[10px]', md: 'size-9 text-xs', lg: 'size-12 text-sm' } as const;

	function tintIndex(label: string): number {
		let h = 0;
		for (let i = 0; i < label.length; i++) h = (h * 31 + label.charCodeAt(i)) | 0;
		return Math.abs(h) % 7;
	}
</script>

<span
	aria-hidden="true"
	data-tint={tintIndex(name)}
	class="ao-avatar relative inline-flex shrink-0 items-center justify-center rounded-full bg-primary/20 font-semibold text-brand-text-strong {sizes[
		size
	]} {className}"
>
	{initialsOf(name)}
	{#if remote}
		<span
			class={['ao-avatar-remote', `size-${size}`, remote !== 'active' && 'is-warn']}
			data-testid="avatar-remote-badge"
			data-remote-lease={remote}
			aria-hidden="true"
		>
			<Monitor class="ao-avatar-remote-ico" strokeWidth={2.2} aria-hidden="true" />
		</span>
	{/if}
</span>

<style>
	.ao-avatar-remote {
		position: absolute;
		left: -3px;
		bottom: -2px;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		width: 14px;
		height: 14px;
		border-radius: 999px;
		background: var(--surface-sunken, var(--exec-well));
		color: var(--fg-secondary, var(--exec-body));
		box-shadow:
			0 0 0 1.5px var(--exec-avatar-ring, var(--surface)),
			inset 0 0 0 1px var(--exec-border-hi, var(--line-strong));
		pointer-events: none;
	}
	.ao-avatar-remote.size-sm {
		left: -3px;
		bottom: -2px;
		width: 12px;
		height: 12px;
	}
	.ao-avatar-remote.size-lg {
		left: -2px;
		bottom: -2px;
		width: 16px;
		height: 16px;
	}
	.ao-avatar-remote :global(.ao-avatar-remote-ico) {
		width: 9px;
		height: 9px;
	}
	.ao-avatar-remote.size-sm :global(.ao-avatar-remote-ico) {
		width: 8px;
		height: 8px;
	}
	.ao-avatar-remote.size-lg :global(.ao-avatar-remote-ico) {
		width: 10px;
		height: 10px;
	}
	.ao-avatar-remote.is-warn {
		background: color-mix(in srgb, var(--tone-warn) 22%, var(--surface-sunken, var(--exec-well)));
		color: var(--tone-warn-ink, var(--warning-text));
		box-shadow:
			0 0 0 1.5px var(--exec-avatar-ring, var(--surface)),
			inset 0 0 0 1px var(--tone-warn-ring, var(--warning));
	}
</style>
