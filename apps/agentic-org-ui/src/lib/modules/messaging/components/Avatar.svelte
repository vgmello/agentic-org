<script lang="ts">
	import Monitor from '@lucide/svelte/icons/monitor';
	import { initialsOf } from '$lib/format';
	import { presenceColor, type LeaseState } from '$lib/platform/workspace/presence';
	import { PRESENCE_WORD } from '../model';
	import type { Presence } from '../types';

	/** Agents are squares, people are circles (chat-ux §1). A status dot shows when `presence` is given; a bottom-left PC badge shows when `remote` is set. */
	let {
		name,
		kind,
		presence,
		remote,
		size = 'md'
	}: {
		name: string;
		kind: 'agent' | 'person';
		presence?: Presence;
		remote?: LeaseState;
		size?: 'sm' | 'md';
	} = $props();
</script>

<span
	class="relative inline-flex shrink-0 items-center justify-center bg-primary/20 font-semibold text-brand-text-strong {kind ===
	'agent'
		? 'rounded-md'
		: 'rounded-full'} {size === 'sm' ? 'size-6 text-[10px]' : 'size-9 text-xs'}"
	data-kind={kind}
	aria-hidden={presence ? undefined : 'true'}
>
	{initialsOf(name)}
	{#if presence}
		<span
			class="absolute -right-0.5 -bottom-0.5 size-2.5 rounded-full ring-2 ring-surface"
			style:background-color={presenceColor(presence)}
			data-testid="presence-dot"
			data-presence={presence}
		></span>
		<span class="sr-only">{PRESENCE_WORD[presence]}</span>
	{/if}
	{#if remote}
		<span
			class={['msg-avatar-remote', `size-${size}`, remote !== 'active' && 'is-warn']}
			data-testid="avatar-remote-badge"
			data-remote-lease={remote}
			aria-hidden="true"
		>
			<Monitor class="msg-avatar-remote-ico" strokeWidth={2.2} aria-hidden="true" />
		</span>
	{/if}
</span>

<style>
	.msg-avatar-remote {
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
	.msg-avatar-remote.size-sm {
		left: -3px;
		bottom: -2px;
		width: 12px;
		height: 12px;
	}
	.msg-avatar-remote :global(.msg-avatar-remote-ico) {
		width: 9px;
		height: 9px;
	}
	.msg-avatar-remote.size-sm :global(.msg-avatar-remote-ico) {
		width: 8px;
		height: 8px;
	}
	.msg-avatar-remote.is-warn {
		background: color-mix(in srgb, var(--tone-warn) 22%, var(--surface-sunken, var(--exec-well)));
		color: var(--tone-warn-ink, var(--warning-text));
		box-shadow:
			0 0 0 1.5px var(--exec-avatar-ring, var(--surface)),
			inset 0 0 0 1px var(--tone-warn-ring, var(--warning));
	}
</style>
