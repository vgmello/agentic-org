<script lang="ts">
	import Ellipsis from '@lucide/svelte/icons/ellipsis';
	import Pin from '@lucide/svelte/icons/pin';
	import Users from '@lucide/svelte/icons/users';
	import X from '@lucide/svelte/icons/x';
	import { Badge } from '$lib/components/ui/badge';
	import { Button, buttonVariants } from '$lib/components/ui/button';
	import {
		DropdownMenu,
		DropdownMenuContent,
		DropdownMenuItem,
		DropdownMenuTrigger
	} from '$lib/components/ui/dropdown-menu';
	import { ModalTooltip } from '$lib/components/ui/tooltip';
	import type { Conversation } from '$lib/modules/messaging';
	import { ChatAvatar } from '$lib/modules/messaging/ui';
	import type { PresenceId } from '$lib/platform/workspace/presence';
	import type { LeaseState } from '$lib/proto';
	import InteriorSearchBar from '$lib/components/shell/InteriorSearchBar.svelte';

	let {
		viewTitle,
		subtitle,
		conversation,
		dmPeer,
		searching,
		sample,
		sidebarInline,
		sidebarOpen,
		conversationsId,
		inboxCount,
		pinCount,
		showPins,
		showMembers,
		query,
		heading = $bindable<HTMLHeadingElement | undefined>(),
		sidebarToggle = $bindable<HTMLButtonElement | HTMLAnchorElement | null>(null),
		onopensidebar,
		ontogglepins,
		ontogglemembers,
		onquerychange,
		onclosedm
	}: {
		viewTitle: string;
		subtitle: string;
		conversation?: Conversation;
		dmPeer?: {
			member: { id: string; name: string; kind: 'agent' | 'person' };
			presence?: PresenceId;
			remote?: LeaseState;
		};
		searching: boolean;
		sample: boolean;
		sidebarInline: boolean;
		sidebarOpen: boolean;
		conversationsId: string;
		inboxCount?: number;
		pinCount: number;
		showPins: boolean;
		showMembers: boolean;
		query: string;
		heading?: HTMLHeadingElement;
		sidebarToggle?: HTMLButtonElement | HTMLAnchorElement | null;
		onopensidebar: () => void;
		ontogglepins: (opener: HTMLElement) => void;
		ontogglemembers: (opener: HTMLElement) => void;
		onquerychange: (value: string) => void;
		onclosedm?: (conversationId: string, source: 'row' | 'header') => void;
	} = $props();

	let dmMenuOpen = $state(false);
</script>

<div
	class="chat-conv-head flex flex-wrap items-center justify-between gap-3 border-b border-line px-5 py-3 max-[640px]:px-[8px]"
>
	<div class="min-w-0 max-w-full">
		<div class="flex min-w-0 flex-wrap items-center gap-2">
			{#if !sidebarInline}
				<Button
					bind:ref={sidebarToggle}
					variant="outline"
					size="sm"
					class="h-auto min-h-8 max-w-full flex-wrap px-[min(.625rem,8px)] py-1.5"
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
			{#if dmPeer && !searching}
				{#if dmPeer.remote}
					<button
						type="button"
						data-remote-tip={dmPeer.member.id}
						aria-label="External hybrid session details for {dmPeer.member.name}"
						class="inline-flex shrink-0 rounded-md focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
					>
						<ChatAvatar
							name={dmPeer.member.name}
							kind={dmPeer.member.kind}
							presence={dmPeer.presence}
							remote={dmPeer.remote}
							size="sm"
						/>
					</button>
				{:else}
					<span class="inline-flex shrink-0" aria-hidden="true">
						<ChatAvatar
							name={dmPeer.member.name}
							kind={dmPeer.member.kind}
							presence={dmPeer.presence}
							size="sm"
						/>
					</span>
				{/if}
			{/if}
			<h2
				bind:this={heading}
				tabindex="-1"
				data-remote-tip={dmPeer?.remote && !searching ? dmPeer.member.id : undefined}
				class="min-w-0 max-w-full whitespace-normal {conversation && !searching
					? '[overflow-wrap:anywhere]'
					: ''} text-base/7 font-semibold text-fg focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-ring"
				data-testid="conversation-title"
			>
				{viewTitle}
			</h2>
		</div>
		{#if conversation && !searching}<p class="text-xs/5 text-fg-muted">
				{subtitle}{conversation.archived ? ' · Archived' : ''}
			</p>{/if}
	</div>
	<div class="flex max-w-full flex-wrap items-center gap-2 max-[640px]:w-full">
		{#if sample}<Badge variant="secondary" data-testid="sample-data-note">Sample data</Badge>{/if}
		{#if conversation && !searching}
			<Button
				type="button"
				variant="outline"
				size="sm"
				aria-pressed={showPins}
				data-testid="pins-button"
				onclick={(event) => ontogglepins(event.currentTarget)}
				><Pin aria-hidden="true" /> Pins{#if pinCount}<span
						class="ml-0.5 text-xs/5 text-fg-muted"
						data-testid="pins-count">{pinCount}</span
					>{/if}</Button
			>
			<Button
				type="button"
				variant="outline"
				size="sm"
				aria-pressed={showMembers}
				onclick={(event) => ontogglemembers(event.currentTarget)}
				><Users aria-hidden="true" /> Members</Button
			>
			{#if conversation.kind === 'dm' && onclosedm}
				<DropdownMenu bind:open={dmMenuOpen}>
					<ModalTooltip label="More actions" side="bottom" disabled={dmMenuOpen}>
						<DropdownMenuTrigger
							class="{buttonVariants({
								variant: 'ghost',
								size: 'icon-sm'
							})} text-fg-secondary hover:text-fg"
							aria-label="More actions for the conversation with {viewTitle}"
							data-testid="dm-header-menu"
						>
							<Ellipsis class="size-4" aria-hidden="true" />
						</DropdownMenuTrigger>
					</ModalTooltip>
					<DropdownMenuContent align="end">
						<DropdownMenuItem
							data-testid="dm-header-close"
							onclick={() => onclosedm(conversation.id, 'header')}
						>
							<X class="size-4" aria-hidden="true" />
							Close conversation
						</DropdownMenuItem>
					</DropdownMenuContent>
				</DropdownMenu>
			{/if}
		{/if}
		<InteriorSearchBar
			id="chat-search"
			inputTestId="chat-search"
			value={query}
			onValueChange={onquerychange}
			label="Search chat"
			placeholder="Search · from:@ada in:#atlas has:ask"
			class="w-[clamp(18rem,28vw,25rem)] max-w-full max-[640px]:w-full"
		/>
	</div>
</div>
