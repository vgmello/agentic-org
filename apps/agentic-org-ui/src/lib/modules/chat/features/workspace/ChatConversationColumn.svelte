<!--
  @component
  Main conversation column (header, status callouts, MessageFeed, typing indicator, Composer) for ChatWorkspace.
-->
<script lang="ts">
	import { onDestroy } from 'svelte';
	import ArrowDown from '@lucide/svelte/icons/arrow-down';
	import ArrowUp from '@lucide/svelte/icons/arrow-up';
	import Info from '@lucide/svelte/icons/info';
	import Unplug from '@lucide/svelte/icons/unplug';
	import Callout from '$lib/components/Callout.svelte';
	import { Button } from '$lib/components/ui/button';
	import { useAttachmentOrgId } from '$lib/components/attachments/context';
	import { subscribeAttachmentsSessionEnded } from '$lib/platform/http/attachments-runtime';
	import { maybeShellData } from '$lib/platform/workspace/shell-data-context';
	import type { OrgSnapshot } from '$lib/proto';
	import {
		titleOf,
		useOptionalDraftStore,
		type ChatContext,
		type ChatMessage,
		type ChatState,
		type ChatView,
		type ComposerState,
		type Conversation,
		type ConversationView,
		type MessageRows,
		type Sidebar
	} from '$lib/modules/messaging';
	import { Composer, MessageRow } from '$lib/modules/messaging/ui';
	import { channelOps } from '$lib/modules/messaging/channel-edit';
	import { chatApi } from '../../api';
	import { pendingToMessage } from '../../helpers';
	import type { PendingMessage } from '../../types';
	import {
		computeEarlierAsksAbove,
		jumpToEarlierAsk,
		jumpToLatestMessage,
		syncFeedAfterAskJump,
		type EarlierAsksState,
		type FeedScrollState
	} from './chat-scroll';
	import { collectConversationFiles, resolveConversationHeaderMeta } from './chat-header-model';
	import type { ChatOverlayController } from './chat-overlays.svelte';
	import type { ChatMessageActions } from './chat-workspace-actions';
	import type { MessageLinkStatus } from './chat-location.svelte';
	import ChatMessageLinkNotice from './ChatMessageLinkNotice.svelte';
	import ConversationHeader from './ConversationHeader.svelte';
	import MessageFeed from './MessageFeed.svelte';

	const chatOps = channelOps(chatApi);

	let {
		conversationEl = $bindable<HTMLElement | undefined>(),
		listEl = $bindable<HTMLElement | undefined>(),
		heading = $bindable<HTMLHeadingElement | undefined>(),
		sidebarToggle = $bindable<HTMLButtonElement | HTMLAnchorElement | null>(null),
		detailsToggle = $bindable<HTMLButtonElement | null>(null),
		showMuted = $bindable(false),
		openDigest = $bindable<string | undefined>(),
		inert,
		ui,
		viewTitle,
		snapshot,
		conversation,
		searching,
		sample,
		conversationsId,
		inboxCount,
		pinCount,
		query,
		bridgePreview,
		officeRunning,
		copyAge,
		results,
		view,
		bar,
		convView,
		chatState,
		ctx,
		rows,
		now,
		newAt,
		typing,
		compose,
		leaveMissingThread,
		messageLinkStatus,
		onRetryMessageLink,
		checkingLinkedThread,
		linkedThreadError,
		historyError,
		onRetryHistory,
		cannotRun,
		pendingHere,
		actions,
		channelRowLive,
		onJumpToMessage,
		onQueryChange,
		dialogs,
		onOpenMessage,
		onRemovePending,
		onCloseDm
	}: {
		conversationEl: HTMLElement | undefined;
		listEl: HTMLElement | undefined;
		heading: HTMLHeadingElement | undefined;
		sidebarToggle: HTMLButtonElement | HTMLAnchorElement | null;
		detailsToggle: HTMLButtonElement | null;
		showMuted: boolean;
		openDigest: string | undefined;
		inert: boolean;
		ui: ChatOverlayController;
		viewTitle: string;
		snapshot: OrgSnapshot;
		conversation: Conversation | undefined;
		searching: boolean;
		sample: boolean;
		conversationsId: string;
		inboxCount: number | undefined;
		pinCount: number;
		query: string;
		bridgePreview: boolean;
		officeRunning: boolean;
		copyAge: string | undefined;
		results: ChatMessage[];
		view: ChatView;
		bar: Sidebar;
		convView: ConversationView | undefined;
		chatState: ChatState;
		ctx: ChatContext;
		rows: MessageRows;
		now: string;
		newAt: string | undefined;
		typing: string | undefined;
		compose: ComposerState | undefined;
		leaveMissingThread?: () => void;
		messageLinkStatus?: MessageLinkStatus;
		onRetryMessageLink: () => void;
		checkingLinkedThread: boolean;
		linkedThreadError?: string;
		historyError?: string;
		onRetryHistory: () => Promise<void>;
		cannotRun: readonly string[];
		pendingHere: PendingMessage[];
		actions: ChatMessageActions;
		channelRowLive: (m: ChatMessage) => 'off' | undefined;
		onJumpToMessage: (messageId: string) => void;
		onQueryChange: (value: string) => void;
		dialogs:
			| { browseJoin: (id: string) => Promise<void>; browseRequest: (id: string) => Promise<void> }
			| undefined;
		onOpenMessage: (m: ChatMessage) => void;
		onRemovePending: (key: number) => void;
		onCloseDm?: (conversationId: string, source: 'row' | 'header') => void;
	} = $props();

	const draftStore = useOptionalDraftStore();
	const shellData = maybeShellData();
	const getAmbientOrgId = useAttachmentOrgId();
	const activeOrgId = $derived(getAmbientOrgId?.() ?? '');
	let draftEpoch = $state(0);
	const conversationId = $derived(conversation?.id);
	let lastOrgScope: string | undefined;
	const draftsCache: Record<
		string,
		ReturnType<NonNullable<typeof draftStore>['forThread']>
	> = Object.create(null);
	function clearDraftsCache() {
		for (const key of Object.keys(draftsCache)) delete draftsCache[key];
	}
	const unsubscribeDraftSession = subscribeAttachmentsSessionEnded(() => {
		clearDraftsCache();
		draftEpoch += 1;
	});
	onDestroy(unsubscribeDraftSession);
	function draftsForConversation(id: string | undefined, orgScope: string, epoch: number) {
		if (!draftStore || !id) return undefined;
		if (lastOrgScope !== orgScope) {
			clearDraftsCache();
			lastOrgScope = orgScope;
		}
		const cacheKey = `${epoch}:${orgScope}:${id}`;
		let entry = draftsCache[cacheKey];
		if (!entry) {
			entry = draftStore.forThread(`conversation:${id}`);
			draftsCache[cacheKey] = entry;
		}
		return entry;
	}
	const convDrafts = $derived(draftsForConversation(conversationId, activeOrgId, draftEpoch));
	const composerResetKey = $derived(conversationId ? `conversation:${conversationId}` : '');
	const inboxItems = $derived(
		shellData && (!activeOrgId || shellData.inboxLoadedOrganizationId === activeOrgId)
			? shellData.inboxItems
			: []
	);
	const headerMeta = $derived(
		resolveConversationHeaderMeta({
			view,
			searching,
			conversation,
			chatState,
			ctx,
			snapshot,
			inboxItems
		})
	);
	const fileCount = $derived(
		conversation ? collectConversationFiles(chatState.messages, conversation.id).length : 0
	);
	let feedScroll = $state<FeedScrollState>({ hasNewer: false, unseenCount: 0 });
	let earlierAsks = $state<EarlierAsksState>({ count: 0 });
	const earlierAsksCountLabel = $derived(
		`${earlierAsks.count} earlier ${earlierAsks.count === 1 ? 'request' : 'requests'}`
	);
	const earlierAsksAriaLabel = $derived(
		`${earlierAsksCountLabel} ${earlierAsks.count === 1 ? 'needs' : 'need'} you${earlierAsks.nearestTitle ? `. Nearest: ${earlierAsks.nearestTitle}` : ''}`
	);
	const jumpLabel = $derived(
		feedScroll.unseenCount > 0
			? `${feedScroll.unseenCount} newer ${feedScroll.unseenCount === 1 ? 'message' : 'messages'}`
			: 'Jump to latest'
	);

	function handleJumpLatest() {
		jumpToLatestMessage(listEl);
		feedScroll = { hasNewer: false, unseenCount: 0 };
	}

	function handleJumpEarlierAsk() {
		if (!listEl) return;
		jumpToEarlierAsk(listEl);
		syncFeedAfterAskJump(listEl);
		earlierAsks = computeEarlierAsksAbove(listEl);
	}

	/** Keeps the message text steady when the dedicated top jump row appears or disappears. */
	function compensateAskRowHeight(node: HTMLElement) {
		let prevHeight = node.offsetHeight;
		if (typeof ResizeObserver === 'undefined') return;
		const ro = new ResizeObserver(() => {
			const nextHeight = node.offsetHeight;
			const delta = nextHeight - prevHeight;
			prevHeight = nextHeight;
			if (delta !== 0 && listEl && listEl.scrollTop > 0) {
				listEl.scrollTop = Math.max(0, listEl.scrollTop + delta);
			}
		});
		ro.observe(node);
		return () => ro.disconnect();
	}
</script>

{#snippet rowFor(m: ChatMessage, extra: { where?: string; open?: boolean } = {})}
	<MessageRow
		message={m}
		{ctx}
		rowData={rows.forMessage(m)}
		{now}
		readOnly={bridgePreview}
		{officeRunning}
		active={ui.rowIsActive(m)}
		askDraftFor={draftsForConversation(m.conversation_id, activeOrgId, draftEpoch)?.ask}
		onmenu={ui.menuChanged}
		where={extra.where}
		onreact={actions.react}
		onthread={ui.openThread}
		onturn={actions.turn}
		onmute={actions.mute}
		onpin={chatOps.pin ? actions.pin : undefined}
		onanswer={actions.answer}
		onaccept={actions.accept}
		onhandback={chatOps.handBack ? actions.handBack : undefined}
		onwithdraw={actions.withdraw}
		onopen={extra.open ? onOpenMessage : undefined}
	/>
{/snippet}

<section
	bind:this={conversationEl}
	{inert}
	class="chat-canvas flex min-w-0 flex-1 flex-col overflow-y-auto"
	aria-label="Conversation"
>
	<ConversationHeader
		{viewTitle}
		meta={headerMeta}
		{conversation}
		{searching}
		{sample}
		sidebarInline={ui.sidebarInline}
		sidebarOpen={ui.sidebarOpen}
		{conversationsId}
		{inboxCount}
		{pinCount}
		{fileCount}
		showPins={ui.showPins}
		showMembers={ui.showMembers}
		showFiles={ui.showFiles}
		showDetails={ui.showDetails}
		{query}
		resultCount={results.length}
		bind:heading
		bind:sidebarToggle
		bind:detailsToggle
		bind:searchOpen={ui.searchOpen}
		onopensidebar={ui.openSidebar}
		ontogglepins={ui.togglePins}
		ontogglemembers={ui.toggleMembers}
		ontogglefiles={ui.toggleFiles}
		ontoggledetails={ui.toggleDetails}
		onjumptomessage={onJumpToMessage}
		onquerychange={onQueryChange}
		onclosedm={onCloseDm}
	/>

	{#if bridgePreview}
		<Callout data-testid="bridge-preview">
			{#snippet icon()}<Info class="size-4" aria-hidden="true" />{/snippet}
			<p>
				Previewing how a bridge (Slack, Teams or Discord) shows this: read-only here, and asks to
				the owner and approvals open in Agentic Org.
			</p>
		</Callout>
	{/if}
	{#if !officeRunning}
		<Callout data-testid="office-down">
			{#snippet icon()}<Unplug class="size-4" aria-hidden="true" />{/snippet}
			<p>
				Read-only from the last copy. The office isn't running.{copyAge ? ` ${copyAge}` : ''}
			</p>
		</Callout>
	{/if}

	{#if historyError && !leaveMissingThread}
		<Callout role="status" data-testid="chat-history-error" class="mx-4 mb-3">
			<div class="flex flex-wrap items-center justify-between gap-2">
				<p>{historyError}</p>
				<Button type="button" variant="outline" size="sm" onclick={() => void onRetryHistory()}>
					Retry messages
				</Button>
			</div>
		</Callout>
	{/if}

	<div {@attach compensateAskRowHeight} class="shrink-0">
		{#if conversation && !searching && view.type === 'conversation' && earlierAsks.count > 0}
			<div class="flex justify-center px-4 py-1.5 max-[640px]:px-2">
				<button
					type="button"
					data-testid="chat-asks-jump"
					aria-label={earlierAsksAriaLabel}
					onclick={handleJumpEarlierAsk}
					class="chat-asks-jump-btn inline-flex min-h-8 max-w-full items-center gap-1.5 rounded-full px-3 py-1 text-xs/5 font-semibold shadow-sm transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus motion-reduce:transition-none max-[640px]:w-full max-[640px]:justify-center"
				>
					<ArrowUp class="size-3.5 shrink-0" aria-hidden="true" />
					<span class="shrink-0 tabular-nums">{earlierAsksCountLabel}</span>
					{#if earlierAsks.nearestTitle}
						<span class="min-w-0 truncate font-normal opacity-85">· {earlierAsks.nearestTitle}</span
						>
					{/if}
				</button>
			</div>
		{/if}
	</div>

	<MessageFeed
		bind:listEl
		{searching}
		{results}
		{view}
		{bar}
		{conversation}
		{convView}
		{chatState}
		{ctx}
		{rows}
		{now}
		{newAt}
		highlight={ui.highlight}
		pendingCount={pendingHere.length}
		latestPendingKey={pendingHere.at(-1)?.key ?? 0}
		bind:showMuted
		bind:openDigest
		{channelRowLive}
		{rowFor}
		onopenthread={ui.openThread}
		{officeRunning}
		onjoin={() => dialogs?.browseJoin(conversation!.id) ?? Promise.resolve()}
		onrequest={chatOps.requestInvitation
			? () => dialogs?.browseRequest(conversation!.id) ?? Promise.resolve()
			: undefined}
		onScrollStateChange={(next) => (feedScroll = next)}
		onEarlierAsksChange={(next) => (earlierAsks = next)}
	>
		{#snippet undelivered()}
			{#each pendingHere as p (p.key)}
				{@const message = pendingToMessage(p, ctx.actor, now)}
				<MessageRow
					{message}
					{ctx}
					rowData={rows.forMessage(message)}
					{now}
					{officeRunning}
					delivery={{ status: p.status, error: p.error }}
					oncheck={() => void actions.checkStatus(p)}
					onretry={(button) => void actions.deliver(p, true, button)}
					ondismiss={() => onRemovePending(p.key)}
				/>
			{/each}
		{/snippet}
	</MessageFeed>

	{#if conversation && !searching && feedScroll.hasNewer}
		<div class="flex shrink-0 justify-center px-4 pt-1.5 max-[640px]:px-2">
			<button
				type="button"
				data-testid="chat-latest-jump"
				aria-label={feedScroll.unseenCount > 0 ? `${jumpLabel}, jump to the latest` : jumpLabel}
				onclick={handleJumpLatest}
				class="inline-flex min-h-8 items-center gap-1.5 rounded-full bg-surface-overlay px-3 py-1 text-xs/5 font-semibold text-fg shadow-sm ring-1 ring-line transition-colors hover:bg-surface-raised focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus motion-reduce:transition-none max-[640px]:w-full max-[640px]:justify-center"
			>
				<ArrowDown class="size-3.5 shrink-0" aria-hidden="true" />
				<span>{jumpLabel}</span>
			</button>
		</div>
	{/if}

	{#if messageLinkStatus}
		<ChatMessageLinkNotice status={messageLinkStatus} onRetry={onRetryMessageLink} />
	{:else if leaveMissingThread && checkingLinkedThread}
		<Callout role="status" data-testid="chat-thread-loading" class="mx-4 mb-3">
			Opening thread…
		</Callout>
	{:else if linkedThreadError}
		<Callout role="status" data-testid="chat-thread-retry" class="mx-4 mb-3">
			<div class="flex flex-wrap items-center justify-between gap-2">
				<p>{linkedThreadError}</p>
				<Button type="button" variant="outline" size="sm" onclick={() => void onRetryHistory()}>
					Retry
				</Button>
			</div>
		</Callout>
	{:else if leaveMissingThread}
		<Callout role="status" data-testid="chat-thread-unavailable" class="mx-4 mb-3">
			<div class="flex flex-wrap items-center justify-between gap-2">
				<p>This thread is unavailable.</p>
				{#if conversation}
					<Button type="button" variant="outline" size="sm" onclick={() => leaveMissingThread?.()}>
						Continue in conversation
					</Button>
				{/if}
			</div>
		</Callout>
	{:else if conversation && !searching}
		<div class="px-5 pb-1 text-xs/5 text-fg-muted" aria-live="polite" data-testid="typing">
			{typing ?? ' '}
		</div>
		<Composer
			placeholder={bridgePreview
				? 'Read-only in the preview'
				: `Message ${titleOf(conversation, ctx, ctx.actor)}`}
			canWrite={!!compose?.canWrite && !bridgePreview}
			note={compose?.note}
			{cannotRun}
			{conversation}
			{ctx}
			resetKey={composerResetKey}
			draft={convDrafts?.reply}
			allowAnnouncement
			onsend={(t, o) => actions.submit(t, o, conversation, undefined)}
		/>
	{/if}
</section>

<style>
	.chat-asks-jump-btn {
		color: var(--tone-warn-ink);
		background: var(--tone-warn-soft, var(--tone-warn-bg));
		box-shadow: inset 0 0 0 1px var(--tone-warn-ring);
	}
	.chat-asks-jump-btn:hover {
		background: color-mix(
			in srgb,
			var(--tone-warn-soft, var(--tone-warn-bg)) 80%,
			var(--surface-raised)
		);
	}
</style>
