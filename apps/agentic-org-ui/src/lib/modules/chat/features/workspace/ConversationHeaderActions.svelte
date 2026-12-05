<!--
  @component
  Right-hand Chat header actions cluster:
  - >=1000px inline metadata: Project + N members ghost buttons (channels) or pending requests / presence (DMs)
  - Matching ghost buttons: Files, Pins, <1000px Details toggle, and icon-toggled Search button (with Tooltips)
-->
<script lang="ts">
	import Bell from '@lucide/svelte/icons/bell';
	import Ellipsis from '@lucide/svelte/icons/ellipsis';
	import Files from '@lucide/svelte/icons/files';
	import Folder from '@lucide/svelte/icons/folder';
	import Info from '@lucide/svelte/icons/info';
	import Pin from '@lucide/svelte/icons/pin';
	import Search from '@lucide/svelte/icons/search';
	import Users from '@lucide/svelte/icons/users';
	import X from '@lucide/svelte/icons/x';
	import { mergeProps } from 'bits-ui';
	import { resolve } from '$app/paths';
	import { Badge } from '$lib/components/ui/badge';
	import {
		DropdownMenu,
		DropdownMenuContent,
		DropdownMenuItem,
		DropdownMenuTrigger
	} from '$lib/components/ui/dropdown-menu';
	import * as Tooltip from '$lib/components/ui/tooltip';
	import type { Conversation } from '$lib/modules/messaging';
	import type { ConversationHeaderMeta } from './chat-header-model';

	let {
		viewTitle,
		meta,
		conversation,
		searching,
		sample,
		pinCount,
		fileCount,
		showPins,
		showMembers,
		showFiles,
		showDetails,
		searchExpanded,
		shortcutsEnabled,
		detailsId,
		searchRowId,
		detailsToggle = $bindable<HTMLButtonElement | null>(null),
		searchToggle = $bindable<HTMLButtonElement | null>(null),
		onTogglePins,
		onToggleMembers,
		onToggleFiles,
		onToggleDetails,
		onToggleSearch,
		onJumpToMessage,
		onCloseDm
	}: {
		viewTitle: string;
		meta: ConversationHeaderMeta;
		conversation?: Conversation;
		searching: boolean;
		sample: boolean;
		pinCount: number;
		fileCount: number;
		showPins: boolean;
		showMembers: boolean;
		showFiles: boolean;
		showDetails: boolean;
		searchExpanded: boolean;
		shortcutsEnabled: boolean;
		detailsId: string;
		searchRowId: string;
		detailsToggle?: HTMLButtonElement | null;
		searchToggle?: HTMLButtonElement | null;
		onTogglePins: (opener: HTMLElement) => void;
		onToggleMembers: (opener: HTMLElement) => void;
		onToggleFiles: (opener: HTMLElement) => void;
		onToggleDetails: () => void;
		onToggleSearch: () => void;
		onJumpToMessage: (messageId: string) => void;
		onCloseDm?: (conversationId: string, source: 'row' | 'header') => void;
	} = $props();

	let dmMenuOpen = $state(false);
	let dmTipOpen = $state(false);

	const hasRequests = $derived(
		Boolean(
			meta.dmRequests && (meta.dmRequests.hereCount > 0 || meta.dmRequests.elsewhereCount > 0)
		)
	);
	const inboxHrefParts = $derived.by(() => {
		const raw = meta.dmRequests?.elsewhereHref ?? '/inbox';
		const qIndex = raw.indexOf('?');
		return qIndex >= 0
			? { pathname: raw.slice(0, qIndex) as '/inbox', suffix: raw.slice(qIndex) }
			: { pathname: raw as '/inbox', suffix: '' };
	});
</script>

{#snippet tipContent(text: string)}
	<Tooltip.Portal>
		<Tooltip.Content
			side="bottom"
			sideOffset={6}
			collisionPadding={8}
			escapeKeydownBehavior="defer-otherwise-close"
			class="z-60 rounded-md border border-line-strong bg-surface-overlay px-2 py-1 text-xs/5 font-medium text-fg shadow-md"
		>
			{text}
		</Tooltip.Content>
	</Tooltip.Portal>
{/snippet}

<div class={['chat-head-actions', showDetails && 'is-details-open']}>
	{#if sample}<Badge variant="secondary" data-testid="sample-data-note">Sample data</Badge>{/if}

	{#if conversation && !searching}
		<div class="chat-head-meta">
			{#if meta.dmPeer}
				{#if hasRequests && meta.dmRequests}
					<div class="chat-dm-requests" data-testid="dm-requests-indicator">
						{#if meta.dmRequests.hereLabel && meta.dmRequests.firstHereId}
							{@const firstAskId = meta.dmRequests.firstHereId}
							<button
								type="button"
								class="chat-req-link chat-req-here"
								data-testid="dm-requests-here"
								onclick={() => onJumpToMessage(firstAskId)}
							>
								<Bell class="size-3.5 shrink-0" aria-hidden="true" />
								<span>{meta.dmRequests.hereLabel}</span>
							</button>
						{/if}
						{#if meta.dmRequests.hereLabel && meta.dmRequests.elsewhereLabel}
							<span class="chat-req-sep" aria-hidden="true">·</span>
						{/if}
						{#if meta.dmRequests.elsewhereLabel}
							<a
								href="{resolve(inboxHrefParts.pathname)}{inboxHrefParts.suffix}"
								class="chat-req-link"
								data-testid="dm-requests-inbox"
							>
								{meta.dmRequests.elsewhereLabel}
							</a>
						{/if}
					</div>
				{:else if meta.dmPeer.presenceWord}
					<span class="chat-dm-status" data-testid="dm-presence-status">
						{meta.dmPeer.presenceWord}
					</span>
				{/if}
			{:else}
				{#if meta.projectLink}
					<a
						href={resolve(meta.projectLink.href as '/projects')}
						class="chat-head-btn"
						data-testid="channel-project-link"
					>
						<Folder class="size-4 shrink-0" aria-hidden="true" />
						<span class="chat-head-project-name">{meta.projectLink.name}</span>
					</a>
				{/if}
				{#if meta.membersLabel}
					<button
						type="button"
						class="chat-head-btn"
						aria-expanded={showMembers}
						data-testid="members-button"
						onclick={(event) => onToggleMembers(event.currentTarget)}
					>
						<Users class="size-4 shrink-0" aria-hidden="true" />
						<span>{meta.membersLabel}</span>
					</button>
				{/if}
			{/if}
		</div>

		<Tooltip.Provider delayDuration={150} ignoreNonKeyboardFocus>
			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<button
							{...mergeProps(props, {
								onclick: (event: MouseEvent & { currentTarget: HTMLButtonElement }) =>
									onToggleFiles(event.currentTarget)
							})}
							type="button"
							class="chat-head-btn"
							aria-expanded={showFiles}
							aria-controls="chat-files-panel"
							aria-label={fileCount > 0 ? `Files, ${fileCount}` : 'Files'}
							data-testid="files-button"
						>
							<Files class="size-4 shrink-0" aria-hidden="true" />
							<span class="chat-head-btn-word">Files</span>{#if fileCount > 0}<span
									class="chat-head-count"
									data-testid="files-count">{fileCount}</span
								>{/if}
						</button>
					{/snippet}
				</Tooltip.Trigger>
				{@render tipContent(`Files in ${viewTitle}`)}
			</Tooltip.Root>

			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<button
							{...mergeProps(props, {
								onclick: (event: MouseEvent & { currentTarget: HTMLButtonElement }) =>
									onTogglePins(event.currentTarget)
							})}
							type="button"
							class="chat-head-btn"
							aria-pressed={showPins}
							aria-label={pinCount > 0 ? `Pins, ${pinCount}` : 'Pins'}
							data-testid="pins-button"
						>
							<Pin class="size-4 shrink-0" aria-hidden="true" />
							{#if pinCount > 0}
								<span class="chat-head-count" data-testid="pins-count">{pinCount}</span>
							{/if}
						</button>
					{/snippet}
				</Tooltip.Trigger>
				{@render tipContent('Pinned messages')}
			</Tooltip.Root>

			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<button
							{...mergeProps(props, { onclick: onToggleDetails })}
							bind:this={detailsToggle}
							type="button"
							class="chat-head-btn chat-details-btn"
							aria-expanded={showDetails}
							aria-controls={detailsId}
							aria-label="Details"
							data-testid="chat-details-toggle"
						>
							<Info class="size-4 shrink-0" aria-hidden="true" />
							<span class="chat-details-word">Details</span>
						</button>
					{/snippet}
				</Tooltip.Trigger>
				{@render tipContent('Conversation details')}
			</Tooltip.Root>
		</Tooltip.Provider>
	{/if}

	<Tooltip.Provider delayDuration={150} ignoreNonKeyboardFocus>
		<Tooltip.Root>
			<Tooltip.Trigger>
				{#snippet child({ props })}
					<button
						{...mergeProps(props, { onclick: onToggleSearch })}
						bind:this={searchToggle}
						type="button"
						class="chat-head-btn"
						aria-expanded={searchExpanded}
						aria-controls={searchRowId}
						aria-label="Search messages in {viewTitle}"
						aria-keyshortcuts={shortcutsEnabled ? '/' : undefined}
						data-testid="chat-search-toggle"
					>
						<Search class="size-4 shrink-0" aria-hidden="true" />
					</button>
				{/snippet}
			</Tooltip.Trigger>
			{@render tipContent(`Search in ${viewTitle}${shortcutsEnabled ? ' (/)' : ''}`)}
		</Tooltip.Root>

		{#if conversation && !searching && conversation.kind === 'dm' && onCloseDm}
			<DropdownMenu
				bind:open={dmMenuOpen}
				onOpenChange={(open) => {
					if (open) dmTipOpen = false;
				}}
			>
				<Tooltip.Root bind:open={dmTipOpen} disabled={dmMenuOpen}>
					<DropdownMenuTrigger>
						{#snippet child({ props: menuProps })}
							<Tooltip.Trigger>
								{#snippet child({ props: tipProps })}
									<button
										{...mergeProps(tipProps, menuProps)}
										type="button"
										class="chat-head-btn"
										aria-label="More actions for the conversation with {viewTitle}"
										data-testid="dm-header-menu"
									>
										<Ellipsis class="size-4 shrink-0" aria-hidden="true" />
									</button>
								{/snippet}
							</Tooltip.Trigger>
						{/snippet}
					</DropdownMenuTrigger>
					{#if !dmMenuOpen}
						{@render tipContent('More actions')}
					{/if}
				</Tooltip.Root>
				<DropdownMenuContent align="end">
					<DropdownMenuItem
						data-testid="dm-header-close"
						onclick={() => onCloseDm(conversation.id, 'header')}
					>
						<X class="size-4" aria-hidden="true" />
						Close conversation
					</DropdownMenuItem>
				</DropdownMenuContent>
			</DropdownMenu>
		{/if}
	</Tooltip.Provider>
</div>

<style>
	.chat-head-actions {
		display: flex;
		flex: 0 1 auto;
		flex-wrap: wrap;
		align-items: center;
		justify-content: flex-end;
		gap: 4px;
		min-width: 0;
		max-width: 100%;
	}
	.chat-head-meta {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px;
		margin-inline-end: 2px;
		min-width: 0;
		max-width: 100%;
	}
	.chat-head-btn {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: 6px;
		min-height: 2rem;
		padding: 4px 8px;
		border: 0;
		border-radius: var(--exec-sm-radius, 6px);
		background: transparent;
		color: var(--fg-secondary);
		font-size: 0.875rem;
		font-weight: 500;
		line-height: 1.25;
		text-decoration: none;
		white-space: nowrap;
		cursor: pointer;
		transition:
			background-color 120ms ease-out,
			color 120ms ease-out;
	}
	.chat-head-btn:hover,
	.chat-head-btn[aria-expanded='true'],
	.chat-head-btn[aria-pressed='true'] {
		background: var(--surface-overlay);
		color: var(--fg);
	}
	.chat-head-btn:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.chat-head-project-name {
		max-width: min(12rem, 100%);
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.chat-head-count {
		font-size: 0.75rem;
		color: var(--fg-muted);
		font-variant-numeric: tabular-nums;
	}
	.chat-dm-requests {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		padding-inline: 6px;
		font-size: 0.875rem;
		white-space: nowrap;
	}
	.chat-dm-status {
		padding-inline: 6px;
		font-size: 0.875rem;
		color: var(--fg-muted);
		white-space: nowrap;
	}
	.chat-req-link {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		padding: 2px 4px;
		border: 0;
		border-radius: 4px;
		background: transparent;
		color: var(--fg-secondary);
		font: inherit;
		font-weight: 500;
		text-decoration: underline;
		text-decoration-color: color-mix(in srgb, currentColor 55%, transparent);
		text-underline-offset: 3px;
		cursor: pointer;
	}
	.chat-req-link:hover {
		color: var(--fg);
		text-decoration-color: currentColor;
	}
	.chat-req-link:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.chat-req-here :global(svg) {
		color: var(--tone-warn-ink, var(--warning-text));
	}
	.chat-req-sep {
		color: var(--fg-muted);
	}
	.chat-details-btn {
		display: none;
	}
	.chat-head-actions.is-details-open .chat-details-btn {
		display: inline-flex;
	}
	@media (max-width: 999px) {
		.chat-head-meta {
			display: none;
		}
		.chat-details-btn {
			display: inline-flex;
		}
	}
	@media (max-width: 639px) {
		.chat-head-actions {
			justify-content: flex-start;
		}
		.chat-head-btn-word {
			position: absolute;
			width: 1px;
			height: 1px;
			overflow: hidden;
			clip-path: inset(50%);
			white-space: nowrap;
		}
	}
	@media (max-width: 359px) {
		.chat-details-word {
			position: absolute;
			width: 1px;
			height: 1px;
			overflow: hidden;
			clip-path: inset(50%);
			white-space: nowrap;
		}
	}
	@media (pointer: coarse), (max-width: 639px) {
		.chat-head-btn {
			min-height: 44px;
			min-width: 44px;
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.chat-head-btn {
			transition: none;
		}
	}
</style>
