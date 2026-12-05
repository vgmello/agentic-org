<script lang="ts">
	import { tick, untrack } from 'svelte';
	import {
		Sheet,
		SheetContent,
		SheetHeader,
		SheetTitle,
		SheetDescription
	} from '$lib/components/ui/sheet';
	import { ModalTooltip } from '$lib/components/ui/tooltip';
	import Pencil from '@lucide/svelte/icons/pencil';
	import Plus from '@lucide/svelte/icons/plus';
	import Search from '@lucide/svelte/icons/search';
	import HeroIcon from '$lib/components/HeroIcon.svelte';
	import type { ChatContext } from '$lib/modules/messaging/engine';
	import type { ChatView, Sidebar } from '$lib/modules/messaging/model';
	import Avatar from '$lib/modules/messaging/components/Avatar.svelte';
	import {
		isTextEntryTarget,
		nextSidebarIndex,
		sidebarNavAction
	} from '$lib/modules/messaging/sidebar-nav';
	import { buildChannelTree } from './chat-channel-tree';
	import { filterChatSidebar } from './chat-sidebar-filter';
	import ChatSidebarRow from './ChatSidebarRow.svelte';
	import ChatSidebarViews from './ChatSidebarViews.svelte';

	/**
	 * Full-height Chat rail (prototype v6 `cfdbffe40`): pinned Find + compose icon at top,
	 * Inbox/Mentions/Threads, Channels (`+` trigger + one-level foldable hyphenated nesting),
	 * and Direct messages (with hover/focus Close DM). Agent-to-agent (`!is_member`) DMs stay
	 * off the main rail.
	 */
	let {
		bar,
		inboxCount,
		view,
		ctx,
		officeRunning,
		closedDmIds,
		container,
		id,
		inline = $bindable(true),
		open = $bindable(false),
		onCloseFocus,
		onselect,
		onnewchannel,
		onnewmessage,
		onbrowse,
		onopendm,
		onclosedm
	}: {
		bar: Sidebar;
		/** The Inbox count the navigation shows; undefined while unknown. */
		inboxCount?: number;
		view: ChatView;
		ctx: ChatContext;
		officeRunning: boolean;
		closedDmIds?: ReadonlySet<string>;
		container?: HTMLElement;
		id: string;
		inline?: boolean;
		open?: boolean;
		onCloseFocus: () => void;
		onselect: (v: ChatView) => void;
		onnewchannel: (opener: HTMLElement) => void;
		onnewmessage: (opener: HTMLElement) => void;
		onbrowse: (opener: HTMLElement) => void;
		onopendm?: (memberId: string) => void;
		onclosedm?: (conversationId: string, source: 'row' | 'header') => void;
	} = $props();

	const item =
		'flex w-full items-start gap-x-[min(.75rem,12px)] rounded-md px-[min(.5rem,8px)] py-1.5 text-left text-sm/6 transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring motion-reduce:transition-none';
	const off = 'text-fg-secondary hover:bg-surface-raised hover:text-fg';
	const activeConversationId = $derived(view.type === 'conversation' ? view.id : undefined);
	const unreadThreads = $derived(bar.threads.reduce((n, t) => n + t.new_replies, 0));
	let findQuery = $state('');
	let collapsedParents = $state<Record<string, boolean>>({});
	let pendingFocusFind = false;
	const trimmedFind = $derived(findQuery.trim().toLowerCase());
	const filtered = $derived(filterChatSidebar(bar, ctx.members, findQuery, ctx.actor, closedDmIds));
	const channelTree = $derived(trimmedFind ? [] : buildChannelTree(filtered.channels));

	function isParentExpanded(parentId: string, kidIds: readonly string[]): boolean {
		return (
			!collapsedParents[parentId] ||
			(!!activeConversationId && kidIds.includes(activeConversationId))
		);
	}

	function toggleFold(parentId: string, currentlyExpanded: boolean) {
		collapsedParents = { ...collapsedParents, [parentId]: currentlyExpanded };
	}

	function handleFindKeydown(event: KeyboardEvent) {
		if (event.isComposing) return;
		if (event.key === 'Escape' && findQuery) {
			event.preventDefault();
			event.stopPropagation();
			findQuery = '';
		} else if (event.key === 'Enter' && trimmedFind) {
			event.preventDefault();
			const first = filtered.channels[0] ?? filtered.dms[0];
			if (first) {
				findQuery = '';
				onselect({ type: 'conversation', id: first.conversation.id });
			} else if (officeRunning && filtered.quickDmCandidates[0] && onopendm) {
				const target = filtered.quickDmCandidates[0].id;
				findQuery = '';
				onopendm(target);
			}
		}
	}

	let nav = $state<HTMLElement | undefined>();
	let findInput = $state<HTMLInputElement | undefined>();
	let bounds = $state({ left: 0, top: 0, width: 0, height: 0 });
	function placeSheet(rect: DOMRect) {
		const top = Math.max(0, rect.top);
		bounds = {
			left: rect.left,
			top,
			width: rect.width,
			height: Math.max(0, Math.min(rect.bottom, innerHeight) - top)
		};
	}
	// The product breakpoint is the available Chat content width, not the viewport.
	$effect(() => {
		const element = container;
		if (!element) return;
		const measure = () => {
			if (!element.isConnected) return;
			const rect = element.getBoundingClientRect();
			const active = document.activeElement;
			const wasInList = !!active && !!nav?.contains(active);
			const wasInline = inline;
			inline = rect.width >= 768;
			placeSheet(rect);
			if (inline) open = false;
			if (wasInline && !inline && wasInList)
				void tick().then(() => {
					if (
						!open &&
						(document.activeElement === document.body || document.activeElement === active)
					)
						onCloseFocus();
				});
		};
		untrack(measure);
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		window.addEventListener('resize', measure);
		return () => {
			observer.disconnect();
			window.removeEventListener('resize', measure);
		};
	});

	export function focusSelected(preferred?: HTMLElement) {
		const target =
			preferred && nav?.contains(preferred)
				? preferred
				: (nav?.querySelector<HTMLElement>('[aria-current="true"]') ??
					nav?.querySelector<HTMLElement>('button'));
		target?.focus();
	}

	export function focusFind() {
		if (!inline && !open) {
			pendingFocusFind = true;
			open = true;
			return;
		}
		pendingFocusFind = false;
		void tick().then(() => findInput?.focus());
	}

	export function focusNeighbourAfterClose(previousIndex: number) {
		void tick().then(() => {
			const dmButtons = [
				...(nav?.querySelectorAll<HTMLElement>('[data-testid="dms"] [data-chat-nav-item]') ?? [])
			];
			const target = dmButtons[previousIndex] ?? dmButtons[previousIndex - 1] ?? findInput;
			target?.focus();
		});
	}

	function handleRowCloseDm(conversationId: string, index: number) {
		if (!onclosedm) return;
		const wasOpen = activeConversationId === conversationId;
		onclosedm(conversationId, 'row');
		if (!wasOpen) focusNeighbourAfterClose(index);
	}

	function handleNavKeydown(event: KeyboardEvent) {
		if (isTextEntryTarget(event.target)) return;
		const direction = sidebarNavAction(event);
		if (!direction || !nav) return;
		const target = event.target;
		if (!(target instanceof HTMLElement)) return;
		const currentItem = target.closest<HTMLElement>('[data-chat-nav-item]');
		if (!currentItem || !nav.contains(currentItem)) return;
		const items = [...nav.querySelectorAll<HTMLElement>('[data-chat-nav-item]')].filter(
			(el) =>
				!(el instanceof HTMLButtonElement && el.disabled) && !el.closest('details:not([open])')
		);
		const currentIndex = items.indexOf(currentItem);
		const nextIndex = nextSidebarIndex(currentIndex, items.length, direction);
		if (nextIndex < 0) return;
		event.preventDefault();
		items[nextIndex]?.focus();
	}
</script>

{#snippet navigation()}
	<!-- keyboard roving handler delegated at nav landmark -->
	<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
	<nav
		bind:this={nav}
		onkeydown={handleNavKeydown}
		class="chat-rail flex h-full w-full min-w-0 shrink-0 flex-col overflow-hidden border-r border-line p-[min(.75rem,12px)]"
		aria-label="Chat"
	>
		<div class="shrink-0 pb-3">
			<div class="relative flex items-center">
				<label class="sr-only" for="{id}-find">Find a conversation</label>
				<Search
					class="pointer-events-none absolute left-2.5 z-1 size-4 text-fg-muted"
					aria-hidden="true"
				/>
				<input
					bind:this={findInput}
					id="{id}-find"
					data-testid="chat-find"
					type="search"
					bind:value={findQuery}
					onkeydown={handleFindKeydown}
					placeholder="Find"
					autocomplete="off"
					aria-describedby="{id}-find-status"
					class="block h-9 w-full rounded-md bg-surface-raised pr-10 pl-8 text-sm/6 text-fg outline-1 -outline-offset-1 outline-line placeholder:text-fg-muted focus:outline-2 focus:-outline-offset-2 focus:outline-focus"
				/>
				<span class="absolute right-1 z-1 inline-flex">
					<ModalTooltip label="New message" side="bottom">
						<button
							type="button"
							data-testid="chat-new-message"
							aria-label="New message"
							disabled={!officeRunning}
							onclick={(event) => onnewmessage(event.currentTarget)}
							class="inline-grid size-7 place-items-center rounded text-fg-secondary transition-colors hover:bg-surface-overlay hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus disabled:opacity-50 disabled:hover:bg-transparent motion-reduce:transition-none"
						>
							<Pencil class="size-4" aria-hidden="true" />
						</button>
					</ModalTooltip>
				</span>
			</div>
			<p class="sr-only" id="{id}-find-status" role="status">
				{#if trimmedFind}{filtered.total}
					{filtered.total === 1 ? 'conversation' : 'conversations'} matching {findQuery.trim()}{/if}
			</p>
		</div>

		<div class="-mx-1 flex min-h-0 flex-1 flex-col gap-y-4 overflow-y-auto px-1 pb-2">
			{#if !trimmedFind}
				<ChatSidebarViews
					{view}
					{inboxCount}
					mentionsCount={bar.mentions.length}
					{unreadThreads}
					{onselect}
				/>
			{/if}

			{#if trimmedFind && filtered.total === 0}
				<div class="space-y-2 px-1" data-testid="chat-find-empty">
					<p class="px-1 text-xs/5 text-fg-muted">No conversations match “{findQuery.trim()}”.</p>
					{#if filtered.quickDmCandidates.length && onopendm}
						<h2 class="px-1 text-xs/6 font-medium text-fg-muted">Start a conversation</h2>
						<ul class="flex flex-col gap-0.5">
							{#each filtered.quickDmCandidates as m (m.id)}
								<li>
									<button
										type="button"
										class="{item} {off}"
										disabled={!officeRunning}
										data-testid="chat-quick-dm"
										onclick={() => {
											findQuery = '';
											onopendm(m.id);
										}}
									>
										<Avatar name={m.name} kind={m.kind} size="sm" />
										<span class="min-w-0 flex-1 truncate">{m.name}</span>
										<span class="shrink-0 text-xs/5 text-fg-muted"
											>{m.kind === 'agent' ? 'Agent' : 'Person'}</span
										>
									</button>
								</li>
							{/each}
						</ul>
					{/if}
				</div>
			{:else}
				{#if !trimmedFind || filtered.channels.length}
					<div>
						<div class="flex items-center justify-between gap-2 pl-2">
							<h2 class="text-xs/6 font-medium text-fg-muted">Channels</h2>
							{#if !trimmedFind}
								<ModalTooltip label="Add channel" side="left">
									<button
										type="button"
										data-testid="chat-add-channel"
										aria-label="Add channel"
										disabled={!officeRunning}
										onclick={(event) => onnewchannel(event.currentTarget)}
										class="inline-grid size-6 place-items-center rounded text-fg-muted transition-colors hover:bg-surface-raised hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus disabled:opacity-50 disabled:hover:bg-transparent motion-reduce:transition-none"
									>
										<Plus class="size-4" aria-hidden="true" />
									</button>
								</ModalTooltip>
							{/if}
						</div>
						<ul class="mt-1 flex flex-col gap-0.5" data-testid="channels">
							{#if trimmedFind}
								{#each filtered.channels as r (r.conversation.id)}
									<ChatSidebarRow
										row={r}
										active={activeConversationId === r.conversation.id}
										onselect={() => {
											findQuery = '';
											onselect({ type: 'conversation', id: r.conversation.id });
										}}
									/>
								{/each}
							{:else}
								{#each channelTree as node (node.row.conversation.id)}
									{@const kidIds = node.kids.map((k) => k.row.conversation.id)}
									{@const expanded =
										node.kids.length > 0 && isParentExpanded(node.row.conversation.id, kidIds)}
									{@const foldId = `${id}-fold-${node.row.conversation.id}`}
									<ChatSidebarRow
										row={node.row}
										active={activeConversationId === node.row.conversation.id}
										hasKids={node.kids.length > 0}
										foldExpanded={expanded}
										foldControlsId={node.kids.length > 0 ? foldId : undefined}
										kidsCount={node.kids.length}
										onselect={() =>
											onselect({ type: 'conversation', id: node.row.conversation.id })}
										ontogglefold={node.kids.length > 0
											? () => toggleFold(node.row.conversation.id, expanded)
											: undefined}
									/>
									{#if expanded}
										<li class="list-none">
											<ul
												id={foldId}
												data-testid="channel-kids"
												data-parent-channel={node.row.conversation.id}
												class="mb-0.5 ml-5 flex flex-col gap-0.5 border-l border-line pl-2"
											>
												{#each node.kids as kid (kid.row.conversation.id)}
													<ChatSidebarRow
														row={kid.row}
														displayName={kid.displayName}
														active={activeConversationId === kid.row.conversation.id}
														onselect={() =>
															onselect({ type: 'conversation', id: kid.row.conversation.id })}
													/>
												{/each}
											</ul>
										</li>
									{/if}
								{/each}
							{/if}
						</ul>
						{#if !trimmedFind}
							<button
								type="button"
								class="{item} {off} mt-1"
								data-testid="browse-channels"
								onclick={(event) => onbrowse(event.currentTarget)}
								><HeroIcon
									class="size-[min(1.5rem,32px)] text-current"
									variant="outline"
									name="hashtag"
								/><span class="min-w-0 flex-1 whitespace-normal">Browse channels</span></button
							>
						{/if}
					</div>
				{/if}

				{#if !trimmedFind || filtered.dms.length}
					<div>
						<h2 class="px-2 text-xs/6 font-medium text-fg-muted">Direct messages</h2>
						<ul class="mt-1 flex flex-col gap-0.5" data-testid="dms">
							{#each filtered.dms as r, index (r.conversation.id)}
								<ChatSidebarRow
									row={r}
									active={activeConversationId === r.conversation.id}
									closable={!trimmedFind && !!onclosedm && r.conversation.kind === 'dm'}
									onselect={() => {
										if (trimmedFind) findQuery = '';
										onselect({ type: 'conversation', id: r.conversation.id });
									}}
									onclosedm={onclosedm
										? () => handleRowCloseDm(r.conversation.id, index)
										: undefined}
								/>
							{/each}
						</ul>
					</div>
				{/if}
			{/if}
		</div>
	</nav>
{/snippet}

{#if inline}
	<div class="h-full w-[256px] shrink-0">{@render navigation()}</div>
{:else}
	<Sheet bind:open>
		<SheetContent
			{id}
			side="left"
			class="gap-0 border-line bg-surface p-0 text-fg"
			style={`left:${bounds.left}px;top:${bounds.top}px;width:${Math.min(256, bounds.width)}px;height:${bounds.height}px;bottom:auto;right:auto;`}
			onOpenAutoFocus={(event) => {
				event.preventDefault();
				// On short screens the shell can scroll before the list opens.
				if (container) placeSheet(container.getBoundingClientRect());
				const wantFind = pendingFocusFind;
				pendingFocusFind = false;
				void tick().then(() => {
					if (!open) return;
					if (wantFind) findInput?.focus();
					else focusSelected();
				});
			}}
			onCloseAutoFocus={(event) => {
				event.preventDefault();
				onCloseFocus();
			}}
		>
			<SheetHeader class="shrink-0 border-b border-line p-4 pr-12">
				<SheetTitle class="min-w-0 whitespace-normal [overflow-wrap:anywhere]"
					>Conversations</SheetTitle
				>
				<SheetDescription class="sr-only"
					>Choose a conversation or start a new one.</SheetDescription
				>
			</SheetHeader>
			<div class="min-h-0 flex-1">{@render navigation()}</div>
		</SheetContent>
	</Sheet>
{/if}

<style>
	.chat-rail {
		background: var(--exec-sidebar-bg);
	}
</style>
