<!--
  @component
  Accessible listbox popup for Chat composer assists: `@` mentions, `#` channels, and `/` commands.
  Textarea retains focus and drives selection via `aria-activedescendant`.
-->
<script lang="ts">
	import type { ChannelOption, MentionOption, SlashCommandDef } from '$lib/modules/messaging/model';

	let {
		resetKey,
		kind,
		mentions = [],
		channels = [],
		slashes = [],
		activeIndex,
		onPickMention,
		onPickChannel,
		onPickSlash
	}: {
		resetKey: string;
		kind: 'mention' | 'channel' | 'slash';
		mentions?: readonly MentionOption[];
		channels?: readonly ChannelOption[];
		slashes?: readonly SlashCommandDef[];
		activeIndex: number;
		onPickMention: (handle: string) => void;
		onPickChannel: (name: string) => void;
		onPickSlash: (cmd: SlashCommandDef) => void;
	} = $props();

	const ariaLabel = $derived(
		kind === 'mention'
			? 'People and agents to mention'
			: kind === 'channel'
				? 'Channels'
				: 'Commands'
	);

	function mentionHint(option: MentionOption): string {
		if (option.kind === 'here') return 'Everyone in this channel';
		const role = option.kind === 'agent' ? 'Agent' : 'Person';
		return option.inConversation ? `${role} · in this conversation` : role;
	}

	function pickOnMouseDown(pick: () => void) {
		return (node: HTMLElement) => {
			const handle = (event: MouseEvent) => {
				event.preventDefault();
				pick();
			};
			node.addEventListener('mousedown', handle);
			return () => node.removeEventListener('mousedown', handle);
		};
	}
</script>

<ul
	id="composer-popup-{resetKey}"
	role="listbox"
	aria-label={ariaLabel}
	class="chat-assist absolute bottom-full left-0 z-20 mb-1.5 max-h-72 w-[min(32rem,100%)] overflow-y-auto rounded-lg bg-surface-sunken p-1 shadow-lg ring-1 ring-line"
	data-testid="composer-popup"
	data-assist-kind={kind}
>
	{#if kind === 'mention'}
		{#each mentions as o, i (o.handle)}
			<li
				id="composer-opt-{resetKey}-{i}"
				role="option"
				aria-selected={i === activeIndex}
				class="chat-assist-opt flex min-h-9 w-full cursor-pointer items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-sm/5 transition-colors motion-reduce:transition-none [@media(pointer:coarse)]:min-h-11 {i ===
				activeIndex
					? 'is-active bg-surface-overlay text-fg'
					: 'text-fg-body hover:bg-surface-raised'}"
				{@attach pickOnMouseDown(() => onPickMention(o.handle))}
			>
				{#if o.kind === 'here'}
					<span
						class="chat-assist-sym inline-grid size-5 shrink-0 place-items-center rounded text-xs font-bold"
						aria-hidden="true">@</span
					>
					<span class="shrink-0 font-semibold text-fg">@here</span>
					<span class="min-w-0 truncate text-xs/5 text-fg-muted">{mentionHint(o)}</span>
				{:else}
					<span
						class="inline-grid size-5 shrink-0 place-items-center rounded-full bg-surface-overlay text-[11px] font-semibold text-fg-secondary ring-1 ring-line"
						aria-hidden="true">{o.name.slice(0, 1).toUpperCase()}</span
					>
					<span class="shrink-0 font-semibold text-fg">{o.name}</span>
					<span class="shrink-0 text-xs/5 text-fg-muted">@{o.handle}</span>
					<span class="ml-auto min-w-0 truncate text-xs/5 text-fg-muted">{mentionHint(o)}</span>
				{/if}
			</li>
		{/each}
	{:else if kind === 'channel'}
		{#each channels as ch, i (ch.id)}
			<li
				id="composer-opt-{resetKey}-{i}"
				role="option"
				aria-selected={i === activeIndex}
				class="chat-assist-opt flex min-h-9 w-full cursor-pointer items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-sm/5 transition-colors motion-reduce:transition-none [@media(pointer:coarse)]:min-h-11 {i ===
				activeIndex
					? 'is-active bg-surface-overlay text-fg'
					: 'text-fg-body hover:bg-surface-raised'}"
				{@attach pickOnMouseDown(() => onPickChannel(ch.name))}
			>
				<span
					class="chat-assist-sym inline-grid size-5 shrink-0 place-items-center rounded text-xs font-bold"
					aria-hidden="true">#</span
				>
				<span class="shrink-0 font-semibold text-fg">#{ch.name}</span>
				{#if ch.purpose}
					<span class="min-w-0 truncate text-xs/5 text-fg-muted">{ch.purpose}</span>
				{/if}
			</li>
		{/each}
	{:else}
		{#each slashes as c, i (c.name)}
			<li
				id="composer-opt-{resetKey}-{i}"
				role="option"
				aria-selected={i === activeIndex}
				class="chat-assist-opt flex min-h-9 w-full cursor-pointer items-baseline gap-2 rounded-md px-2.5 py-2 text-left text-sm/5 transition-colors motion-reduce:transition-none [@media(pointer:coarse)]:min-h-11 {i ===
				activeIndex
					? 'is-active bg-surface-overlay text-fg'
					: 'text-fg-body hover:bg-surface-raised'}"
				{@attach pickOnMouseDown(() => onPickSlash(c))}
			>
				<span
					class="chat-assist-sym inline-grid size-5 shrink-0 place-items-center self-start rounded text-xs font-bold"
					aria-hidden="true">/</span
				>
				<span class="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2 gap-y-0.5">
					<span class="shrink-0 font-mono font-semibold text-fg">{c.usage}</span>
					<span class="min-w-0 text-xs/5 text-fg-muted [overflow-wrap:anywhere]">{c.help}</span>
				</span>
			</li>
		{/each}
	{/if}
</ul>

<style>
	.chat-assist-sym {
		color: var(--tone-accent-ink);
		box-shadow: inset 0 0 0 1px var(--color-line);
	}
	.chat-assist-opt.is-active {
		box-shadow: inset 3px 0 0 var(--tone-accent);
	}
</style>
