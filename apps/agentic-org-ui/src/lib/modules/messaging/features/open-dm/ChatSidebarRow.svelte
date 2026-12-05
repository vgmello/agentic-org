<script lang="ts">
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import X from '@lucide/svelte/icons/x';
	import HeroIcon from '$lib/components/HeroIcon.svelte';
	import { ModalTooltip } from '$lib/components/ui/tooltip';
	import Avatar from '$lib/modules/messaging/components/Avatar.svelte';
	import { PRESENCE_WORD, type ConversationRow } from '$lib/modules/messaging/model';

	let {
		row,
		active,
		displayName,
		hasKids = false,
		foldExpanded = false,
		foldControlsId,
		kidsCount = 0,
		closable = false,
		onselect,
		ontogglefold,
		onclosedm
	}: {
		row: ConversationRow;
		active: boolean;
		displayName?: string;
		hasKids?: boolean;
		foldExpanded?: boolean;
		foldControlsId?: string;
		kidsCount?: number;
		closable?: boolean;
		onselect: () => void;
		ontogglefold?: () => void;
		onclosedm?: () => void;
	} = $props();

	const item =
		'flex w-full items-start gap-x-[min(.75rem,12px)] rounded-md px-[min(.5rem,8px)] py-1.5 text-left text-sm/6 transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring motion-reduce:transition-none';
	const off = 'text-fg-secondary hover:bg-surface-raised hover:text-fg';
	const labelText = $derived(
		displayName ?? (row.conversation.kind === 'channel' ? row.title.slice(1) : row.title)
	);
	const foldLabel = $derived(
		`${foldExpanded ? 'Collapse' : 'Expand'} ${kidsCount} ${kidsCount === 1 ? 'channel' : 'channels'} under ${row.title}`
	);
	const foldTip = $derived(foldExpanded ? 'Collapse subchannels' : 'Expand subchannels');
</script>

<li class={[hasKids && 'chat-has-kids relative', closable && 'chat-dm-row relative']}>
	<button
		type="button"
		class={[item, active ? 'chat-nav-on font-medium text-fg' : off, hasKids && 'pr-7']}
		aria-current={active ? 'true' : undefined}
		aria-label={row.other && row.presence
			? `${row.title}, ${PRESENCE_WORD[row.presence]}${row.mentions ? `, ${row.mentions} mentions` : row.unread ? `, ${row.unread} unread` : ''}`
			: displayName
				? `${row.title}${row.mentions ? `, ${row.mentions} mentions` : row.unread ? `, ${row.unread} unread` : ''}`
				: undefined}
		data-chat-nav-item
		data-testid="conversation-link"
		data-conversation={row.conversation.id}
		data-remote-tip={row.other && row.remote ? row.other.id : undefined}
		onclick={onselect}
	>
		{#if row.conversation.kind === 'channel'}
			<HeroIcon class="size-[min(1.5rem,32px)] text-current" variant="outline" name="hashtag" />
		{:else if row.other}
			<span class="flex shrink-0" aria-hidden="true"
				><Avatar
					name={row.other.name}
					kind={row.other.kind}
					presence={row.presence}
					remote={row.remote}
					size="sm"
				/></span
			>
		{:else}
			<HeroIcon class="size-[min(1.5rem,32px)] text-current" variant="outline" name="user-group" />
		{/if}
		<span class="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
			<span
				class={[
					'min-w-0 max-w-full whitespace-normal [overflow-wrap:anywhere]',
					row.unread && 'font-semibold text-fg'
				]}>{labelText}</span
			>
			{#if row.other && row.presence}<span
					class="chat-row-trail max-w-full shrink-0 text-xs/5 text-fg-secondary"
					data-testid="dm-status">{PRESENCE_WORD[row.presence]}</span
				>{/if}
			{#if row.mentions > 0}
				<span
					class="chat-row-trail shrink-0 rounded-full bg-primary px-1.5 text-xs/5 font-semibold text-on-emphasis tabular-nums"
					aria-label="{row.mentions} mentions"
					data-testid="mention-count">{row.mentions}</span
				>
			{:else if row.unread > 0}
				<span
					class="chat-row-trail chat-unread-pill shrink-0 rounded-full px-1.5 text-xs/5 font-semibold tabular-nums"
					aria-label="{row.unread} unread"
					data-testid="unread-count">{row.unread}</span
				>
			{/if}
		</span>
	</button>

	{#if hasKids && ontogglefold}
		<span class="chat-fold-wrap absolute top-1/2 right-0.5 -translate-y-1/2">
			<ModalTooltip label={foldTip} side="left">
				<button
					type="button"
					class="inline-grid size-[22px] place-items-center rounded text-fg-muted transition-colors hover:bg-surface-raised hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus motion-reduce:transition-none"
					aria-expanded={foldExpanded}
					aria-controls={foldControlsId}
					aria-label={foldLabel}
					data-testid="channel-fold"
					data-channel-parent={row.conversation.id}
					onclick={ontogglefold}
				>
					<ChevronRight
						class={[
							'size-3.5 transition-transform duration-150 motion-reduce:transition-none',
							foldExpanded && 'rotate-90'
						]}
						aria-hidden="true"
					/>
				</button>
			</ModalTooltip>
		</span>
	{/if}

	{#if closable && onclosedm}
		<span class="chat-dm-close-wrap">
			<ModalTooltip label="Close conversation" side="left">
				<button
					type="button"
					class="chat-dm-close inline-grid size-7 place-items-center rounded text-fg-muted transition-colors hover:bg-surface-raised hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus motion-reduce:transition-none"
					aria-label="Close conversation with {row.title}"
					data-testid="chat-dm-close"
					data-conversation-close={row.conversation.id}
					onclick={onclosedm}
				>
					<X class="size-4" aria-hidden="true" />
				</button>
			</ModalTooltip>
		</span>
	{/if}
</li>

<style>
	.chat-nav-on {
		background: var(--tone-accent-bg);
		color: var(--exec-ink);
		box-shadow: inset 0 0 0 1px var(--tone-accent-ring);
	}
	.chat-unread-pill {
		background: var(--tone-accent-bg);
		color: var(--tone-accent-ink);
	}
	.chat-dm-close-wrap {
		position: absolute;
		inset-block: 0;
		inset-inline-end: 4px;
		margin-block: auto;
		display: inline-flex;
		align-items: center;
		opacity: 0;
		pointer-events: none;
	}
	.chat-dm-row:is(:hover, :focus-within) > .chat-dm-close-wrap {
		opacity: 1;
		pointer-events: auto;
	}
	.chat-dm-row:is(:hover, :focus-within) > button :global(.chat-row-trail) {
		visibility: hidden;
	}
	@media (pointer: coarse) {
		.chat-dm-row > button {
			min-height: 44px;
		}
		.chat-dm-close {
			width: 44px;
			height: 44px;
		}
		.chat-dm-row:has(> button[aria-current='true']) > .chat-dm-close-wrap {
			opacity: 1;
			pointer-events: auto;
		}
		.chat-dm-row:has(> button[aria-current='true']) > button :global(.chat-row-trail) {
			visibility: hidden;
		}
	}
</style>
