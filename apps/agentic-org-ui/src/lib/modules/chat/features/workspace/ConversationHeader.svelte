<!--
  @component
  One-line Chat header (Title | description) matching v6 prototype cfdbffe40:
  - DM avatar with top-right agent sparkle badge and Role · Agent subtitle
  - Responsive wrapping (description moves below title without divider when > 2 lines or narrow)
  - Delegates header actions, <1000px Details <dl> drawer, and toggled search row to focused child components
-->
<script lang="ts">
	import { tick } from 'svelte';
	import Bell from '@lucide/svelte/icons/bell';
	import Eye from '@lucide/svelte/icons/eye';
	import Sparkles from '@lucide/svelte/icons/sparkles';
	import { resolve } from '$app/paths';
	import { Button } from '$lib/components/ui/button';
	import type { Conversation } from '$lib/modules/messaging';
	import { ChatAvatar } from '$lib/modules/messaging/ui';
	import { singleKeyShortcutsOn } from '$lib/platform/workspace/shortcuts';
	import { createTitleWrapAttachment } from './chat-header-dom';
	import type { ConversationHeaderMeta } from './chat-header-model';
	import ConversationDetailsDrawer from './ConversationDetailsDrawer.svelte';
	import ConversationHeaderActions from './ConversationHeaderActions.svelte';
	import ConversationSearchRow from './ConversationSearchRow.svelte';

	let {
		viewTitle,
		meta,
		conversation,
		searching,
		sample,
		sidebarInline,
		sidebarOpen,
		conversationsId,
		inboxCount,
		pinCount,
		fileCount,
		showPins,
		showMembers,
		showFiles,
		showDetails,
		query,
		resultCount,
		heading = $bindable<HTMLHeadingElement | undefined>(),
		sidebarToggle = $bindable<HTMLButtonElement | HTMLAnchorElement | null>(null),
		detailsToggle = $bindable<HTMLButtonElement | null>(null),
		searchOpen = $bindable(false),
		onopensidebar,
		ontogglepins,
		ontogglemembers,
		ontogglefiles,
		ontoggledetails,
		onjumptomessage,
		onquerychange,
		onclosedm
	}: {
		viewTitle: string;
		meta: ConversationHeaderMeta;
		conversation?: Conversation;
		searching: boolean;
		sample: boolean;
		sidebarInline: boolean;
		sidebarOpen: boolean;
		conversationsId: string;
		inboxCount?: number;
		pinCount: number;
		fileCount: number;
		showPins: boolean;
		showMembers: boolean;
		showFiles: boolean;
		showDetails: boolean;
		query: string;
		resultCount: number;
		heading?: HTMLHeadingElement;
		sidebarToggle?: HTMLButtonElement | HTMLAnchorElement | null;
		detailsToggle?: HTMLButtonElement | null;
		searchOpen?: boolean;
		onopensidebar: () => void;
		ontogglepins: (opener: HTMLElement) => void;
		ontogglemembers: (opener: HTMLElement) => void;
		ontogglefiles: (opener: HTMLElement) => void;
		ontoggledetails: () => void;
		onjumptomessage: (messageId: string) => void;
		onquerychange: (value: string) => void;
		onclosedm?: (conversationId: string, source: 'row' | 'header') => void;
	} = $props();

	const uid = $props.id();
	const detailsId = `${uid}-details`;
	const searchRowId = `${uid}-search-row`;
	const shortcutsEnabled = $derived(singleKeyShortcutsOn());

	let searchInputEl = $state<HTMLInputElement | null>(null);
	let searchToggleEl = $state<HTMLButtonElement | null>(null);
	let descBelow = $state(false);

	const searchExpanded = $derived(searchOpen || query.trim() !== '' || searching);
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

	async function openSearch() {
		searchOpen = true;
		await tick();
		searchInputEl?.focus();
	}

	async function closeSearch() {
		if (query.trim() !== '') onquerychange('');
		searchOpen = false;
		await tick();
		searchToggleEl?.focus();
	}

	function toggleSearch() {
		if (searchExpanded) void closeSearch();
		else void openSearch();
	}

	const titleWrapLayoutKey = $derived(
		meta.description
			? [
					conversation?.id ?? '',
					viewTitle,
					meta.description,
					searching ? '1' : '0',
					sidebarInline ? '1' : '0',
					meta.projectLink?.href ?? '',
					meta.memberCount,
					meta.dmRequests?.hereCount ?? 0,
					meta.dmRequests?.elsewhereCount ?? 0,
					inboxCount ?? ''
				].join('\u001f')
			: ''
	);
	const watchTitleWrap = createTitleWrapAttachment(
		(below) => {
			descBelow = below;
		},
		() => titleWrapLayoutKey
	);
</script>

<div class={['chat-conv-head', descBelow && 'is-desc-below']} {@attach watchTitleWrap}>
	<div class="chat-head-main">
		{#if !sidebarInline}
			<Button
				bind:ref={sidebarToggle}
				variant="outline"
				size="sm"
				class="h-auto min-h-8 max-w-full shrink-0 flex-wrap px-[min(.625rem,8px)] py-1.5 text-fg motion-reduce:transition-none"
				aria-haspopup="dialog"
				aria-expanded={sidebarOpen}
				aria-controls={conversationsId}
				aria-label={`Conversations${inboxCount ? `, ${inboxCount} ${inboxCount === 1 ? 'needs' : 'need'} you` : ''}`}
				onclick={onopensidebar}
			>
				Conversations
				{#if inboxCount}<span
						class="rounded-full bg-warning px-1.5 text-xs/5 font-semibold text-on-warning"
						aria-hidden="true">{inboxCount}</span
					>{/if}
			</Button>
		{/if}

		{#if meta.dmPeer && !searching}
			<span class="chat-head-av">
				{#if meta.dmPeer.remote}
					<button
						type="button"
						data-remote-tip={meta.dmPeer.member.id}
						aria-label="External hybrid session details for {meta.dmPeer.member.name}"
						class="inline-flex shrink-0 rounded-md focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
					>
						<ChatAvatar
							name={meta.dmPeer.member.name}
							kind={meta.dmPeer.member.kind}
							presence={meta.dmPeer.presence}
							remote={meta.dmPeer.remote}
							size="md"
						/>
					</button>
				{:else}
					<span class="inline-flex shrink-0" aria-hidden="true">
						<ChatAvatar
							name={meta.dmPeer.member.name}
							kind={meta.dmPeer.member.kind}
							presence={meta.dmPeer.presence}
							size="md"
						/>
					</span>
				{/if}
				{#if meta.dmPeer.member.kind === 'agent'}
					<span class="chat-av-star" data-testid="dm-agent-sparkle" aria-hidden="true">
						<Sparkles class="chat-av-star-ico" strokeWidth={2.2} aria-hidden="true" />
					</span>
				{/if}
			</span>
		{/if}

		<div class="chat-titleline">
			<h2
				bind:this={heading}
				tabindex="-1"
				data-remote-tip={meta.dmPeer?.remote && !searching ? meta.dmPeer.member.id : undefined}
				class="chat-title-heading text-base/7 font-semibold text-fg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring focus-visible:outline-solid {conversation &&
				!searching
					? '[overflow-wrap:anywhere]'
					: ''}"
				data-testid="conversation-title"
			>
				{viewTitle}
			</h2>
			{#if meta.description && !searching}
				<span class="chat-desc-sep" aria-hidden="true"></span>
				<p class="chat-desc" data-testid="conversation-description">{meta.description}</p>
			{/if}
		</div>
		{#if meta.readingAsOwner && !searching && !showDetails}
			<span class="chat-readas-tag" data-testid="reading-as-owner-tag">
				<Eye class="size-3.5 shrink-0" aria-hidden="true" />
				<span>Reading as the owner</span>
			</span>
		{/if}

		{#if meta.dmPeer && hasRequests && !searching && !showDetails && meta.dmRequests}
			<span class="chat-req-tag" data-testid="dm-requests-compact">
				{#if meta.dmRequests.hereLabel && meta.dmRequests.firstHereId}
					{@const firstAskId = meta.dmRequests.firstHereId}
					<button
						type="button"
						class="chat-req-link chat-req-here"
						onclick={() => onjumptomessage(firstAskId)}
					>
						<Bell class="size-3.5 shrink-0" aria-hidden="true" />
						<span>{meta.dmRequests.hereLabel}</span>
					</button>
				{/if}
				{#if meta.dmRequests.hereLabel && meta.dmRequests.compactElsewhereLabel}
					<span class="chat-req-sep" aria-hidden="true">·</span>
				{/if}
				{#if meta.dmRequests.compactElsewhereLabel}
					<a href="{resolve(inboxHrefParts.pathname)}{inboxHrefParts.suffix}" class="chat-req-link">
						{meta.dmRequests.compactElsewhereLabel}
					</a>
				{/if}
			</span>
		{/if}
	</div>

	<ConversationHeaderActions
		{viewTitle}
		{meta}
		{conversation}
		{searching}
		{sample}
		{pinCount}
		{fileCount}
		{showPins}
		{showMembers}
		{showFiles}
		{showDetails}
		{searchExpanded}
		{shortcutsEnabled}
		{detailsId}
		{searchRowId}
		bind:detailsToggle
		bind:searchToggle={searchToggleEl}
		onTogglePins={ontogglepins}
		onToggleMembers={ontogglemembers}
		onToggleFiles={ontogglefiles}
		onToggleDetails={ontoggledetails}
		onToggleSearch={toggleSearch}
		onJumpToMessage={onjumptomessage}
		onCloseDm={onclosedm}
	/>

	{#if showDetails && conversation && !searching}
		<ConversationDetailsDrawer
			id={detailsId}
			{meta}
			{showMembers}
			onToggleMembers={ontogglemembers}
			onJumpToMessage={onjumptomessage}
		/>
	{/if}
</div>

{#if searchExpanded}
	<ConversationSearchRow
		id={searchRowId}
		conversationTitle={viewTitle}
		value={query}
		{resultCount}
		{searching}
		bind:inputEl={searchInputEl}
		onValueChange={onquerychange}
		onClose={() => void closeSearch()}
	/>
{/if}

<style>
	.chat-conv-head {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		column-gap: 12px;
		row-gap: 6px;
		padding: 10px 20px;
		border-bottom: 1px solid var(--line);
		min-width: 0;
	}
	.chat-head-main {
		display: flex;
		flex: 1 1 12rem;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px 10px;
		min-width: min(100%, 10rem);
		max-width: 100%;
	}
	.chat-head-av {
		position: relative;
		display: inline-flex;
		flex: none;
	}
	.chat-av-star {
		position: absolute;
		top: -3px;
		right: -3px;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		width: 15px;
		height: 15px;
		border-radius: 999px;
		background: var(--surface);
		color: var(--tone-accent-ink, var(--brand-text));
		box-shadow: 0 0 0 1.5px var(--line);
		pointer-events: none;
	}
	.chat-av-star :global(.chat-av-star-ico) {
		width: 10px;
		height: 10px;
	}
	.chat-titleline {
		display: flex;
		flex: 1 1 6rem;
		flex-wrap: wrap;
		align-items: center;
		min-width: min(100%, 6rem);
		max-width: 100%;
	}
	.chat-title-heading {
		flex: 0 1 auto;
		min-width: 0;
		max-width: 100%;
	}
	.chat-desc-sep {
		flex: none;
		align-self: center;
		width: 1px;
		height: 15px;
		margin-inline: 12px;
		background: var(--line-strong);
	}
	.chat-desc {
		flex: 1 1 8rem;
		min-width: 0;
		font-size: 0.875rem;
		font-weight: 400;
		line-height: 1.4;
		color: var(--fg-muted);
		overflow-wrap: break-word;
		word-break: normal;
	}
	.chat-conv-head.is-desc-below .chat-desc-sep {
		display: none;
	}
	.chat-conv-head.is-desc-below .chat-desc {
		flex-basis: 100%;
		padding-block: 2px;
	}
	.chat-readas-tag,
	.chat-req-tag {
		display: none;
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
	@media (max-width: 639px) {
		.chat-conv-head {
			padding: 8px;
			row-gap: 6px;
		}
		.chat-desc,
		.chat-desc-sep {
			display: none;
		}
		.chat-readas-tag {
			display: inline-flex;
			flex: none;
			align-items: center;
			gap: 4px;
			margin-inline-start: auto;
			font-size: 0.75rem;
			font-weight: 600;
			color: var(--fg-secondary);
			white-space: nowrap;
		}
		.chat-req-tag {
			display: inline-flex;
			flex: none;
			flex-wrap: wrap;
			align-items: center;
			gap: 4px;
			margin-inline-start: auto;
			font-size: 0.8125rem;
			color: var(--fg-secondary);
		}
	}
	@media (max-width: 639px), (pointer: coarse) {
		.chat-req-link {
			min-height: 44px;
			padding-inline: 6px;
		}
	}
</style>
