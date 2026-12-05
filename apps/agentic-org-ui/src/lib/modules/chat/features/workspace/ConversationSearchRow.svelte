<!--
  @component
  Icon-toggled in-conversation search bar rendered below the Chat header.
  Supports keyboard Escape to close and restore focus to the header search toggle.
-->
<script lang="ts">
	import Search from '@lucide/svelte/icons/search';
	import X from '@lucide/svelte/icons/x';
	import { mergeProps } from 'bits-ui';
	import { Button } from '$lib/components/ui/button';
	import * as Tooltip from '$lib/components/ui/tooltip';

	let {
		id,
		conversationTitle,
		value,
		resultCount,
		searching,
		inputEl = $bindable<HTMLInputElement | null>(null),
		onValueChange,
		onClose
	}: {
		id: string;
		conversationTitle: string;
		value: string;
		resultCount: number;
		searching: boolean;
		inputEl?: HTMLInputElement | null;
		onValueChange: (value: string) => void;
		onClose: () => void;
	} = $props();

	const statusText = $derived(
		searching ? `${resultCount} ${resultCount === 1 ? 'result' : 'results'}` : ''
	);

	function handleKeydown(event: KeyboardEvent) {
		if (event.isComposing || event.keyCode === 229) return;
		if (event.key !== 'Escape') return;
		if (document.querySelector('[role="tooltip"]')) return;
		event.preventDefault();
		event.stopPropagation();
		onClose();
	}
</script>

<div {id} class="chat-search-row" role="search" data-testid="chat-search-row">
	<Search class="chat-search-ico shrink-0" aria-hidden="true" />
	<label class="sr-only" for="chat-search">Search messages in {conversationTitle}</label>
	<input
		bind:this={inputEl}
		id="chat-search"
		type="search"
		{value}
		oninput={(event) => onValueChange(event.currentTarget.value)}
		onkeydown={handleKeydown}
		placeholder="Search messages in {conversationTitle} · from:@name has:ask"
		autocomplete="off"
		aria-describedby="{id}-status"
		data-testid="chat-search"
		class="chat-search-input"
	/>
	<span id="{id}-status" class="chat-search-status" role="status">{statusText}</span>
	<Tooltip.Provider delayDuration={150} ignoreNonKeyboardFocus>
		<Tooltip.Root>
			<Tooltip.Trigger>
				{#snippet child({ props })}
					<Button
						{...mergeProps(props, { onclick: onClose })}
						type="button"
						variant="ghost"
						size="icon-sm"
						aria-label="Close search"
						data-testid="chat-search-close"
						class="shrink-0 [@media(pointer:coarse)]:size-[44px] [@media(width<=639px)]:size-[44px]"
					>
						<X aria-hidden="true" />
					</Button>
				{/snippet}
			</Tooltip.Trigger>
			<Tooltip.Portal>
				<Tooltip.Content
					side="bottom"
					sideOffset={6}
					escapeKeydownBehavior="defer-otherwise-close"
					class="z-60 rounded-md border border-line-strong bg-surface-overlay px-2 py-1 text-xs/5 font-medium text-fg shadow-md"
				>
					Close search
				</Tooltip.Content>
			</Tooltip.Portal>
		</Tooltip.Root>
	</Tooltip.Provider>
</div>

<style>
	.chat-search-row {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
		min-width: 0;
		padding: 8px 20px;
		border-bottom: 1px solid var(--line);
		color: var(--fg-muted);
	}
	.chat-search-row :global(.chat-search-ico) {
		width: 16px;
		height: 16px;
		color: var(--fg-muted);
	}
	.chat-search-input {
		flex: 1 1 calc(6ch + 24px);
		min-width: min(100%, calc(6ch + 24px));
		width: 100%;
		min-height: 2.25rem;
		padding: 4px 10px;
		border: 1px solid var(--line-strong);
		border-radius: var(--exec-ctrl-radius, 8px);
		background: var(--exec-well, var(--surface-raised));
		color: var(--fg);
		font-size: 0.875rem;
		outline: none;
	}
	.chat-search-input::placeholder {
		color: var(--fg-muted);
		opacity: 1;
	}
	.chat-search-input:focus-visible {
		border-color: var(--focus);
		outline: 2px solid var(--focus);
		outline-offset: 1px;
	}
	.chat-search-input::-webkit-search-cancel-button {
		-webkit-appearance: none;
		appearance: none;
	}
	.chat-search-status {
		flex: none;
		font-size: 0.75rem;
		color: var(--fg-muted);
		white-space: nowrap;
	}
	.chat-search-status:empty {
		display: none;
	}
	@media (max-width: 639px) {
		.chat-search-row {
			padding-inline: 8px;
		}
		.chat-search-input {
			min-height: 44px;
			font-size: 1rem;
		}
	}
</style>
