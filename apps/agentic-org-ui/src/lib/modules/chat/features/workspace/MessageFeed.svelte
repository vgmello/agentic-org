<script lang="ts">
	import type { Snippet } from 'svelte';
	import {
		dayLabel,
		nameOf,
		titleOf,
		type ChatContext,
		type ChatMessage,
		type ChatView,
		type Conversation,
		type MessageRows
	} from '$lib/modules/messaging';
	import { MessageRow } from '$lib/modules/messaging/ui';
	import { nonMemberView, type ConversationView, type Sidebar } from '$lib/modules/messaging/model';
	import type { ChatState } from '$lib/modules/messaging/types';
	import NonMemberBar from './NonMemberBar.svelte';
	import { dayChanged } from '../../helpers';
	import { trackFeedScroll, type EarlierAsksState, type FeedScrollState } from './chat-scroll';

	const SEARCH_FILTERS = [
		'from:@name',
		'in:#channel',
		'member:@name',
		'has:ask',
		'has:thread',
		'has:image',
		'has:file',
		'has:attachment',
		'kind:announcement',
		'kind:handoff',
		'before:2026-11-08',
		'after:2026-11-01'
	];

	let {
		listEl = $bindable<HTMLElement | undefined>(),
		searching,
		results,
		view,
		bar,
		conversation,
		convView,
		chatState,
		ctx,
		rows,
		now,
		newAt,
		highlight,
		pendingCount = 0,
		latestPendingKey = 0,
		showMuted = $bindable(false),
		openDigest = $bindable<string | undefined>(),
		channelRowLive,
		rowFor,
		undelivered,
		officeRunning = true,
		onjoin,
		onrequest,
		onopenthread,
		onScrollStateChange,
		onEarlierAsksChange
	}: {
		listEl?: HTMLElement;
		searching: boolean;
		results: ChatMessage[];
		view: ChatView;
		bar: Sidebar;
		conversation?: Conversation;
		convView?: ConversationView;
		chatState: ChatState;
		ctx: ChatContext;
		rows: MessageRows;
		now: string;
		newAt?: string;
		highlight?: string;
		pendingCount?: number;
		latestPendingKey?: number;
		showMuted?: boolean;
		openDigest?: string;
		channelRowLive: (message: ChatMessage) => 'off' | undefined;
		rowFor: Snippet<[ChatMessage, { where?: string; open?: boolean }?]>;
		undelivered: Snippet;
		officeRunning?: boolean;
		onjoin: () => Promise<void>;
		onrequest?: () => Promise<void>;
		onopenthread: (message: ChatMessage, opener: HTMLElement) => void;
		onScrollStateChange?: (state: FeedScrollState) => void;
		onEarlierAsksChange?: (state: EarlierAsksState) => void;
	} = $props();

	const outside = $derived(conversation ? nonMemberView(ctx, conversation) : undefined);
	const feedVersion = $derived(
		`${conversation?.id ?? ''}:${convView?.shown.length ?? 0}:${convView?.shown[convView.shown.length - 1]?.id ?? ''}:${pendingCount}:${latestPendingKey}:${highlight ?? ''}`
	);
</script>

<div
	bind:this={listEl}
	use:trackFeedScroll={{
		active: Boolean(conversation && convView && !searching && view.type === 'conversation'),
		conversationId: conversation?.id,
		hasDeepLink: Boolean(highlight),
		highlight,
		latestPendingKey,
		version: feedVersion,
		onState: (state) => onScrollStateChange?.(state),
		onEarlierAsks: (state) => onEarlierAsksChange?.(state)
	}}
	data-focus-scope
	class="chat-msgs-canvas min-h-16 flex-1 overflow-y-auto px-3 py-3 max-[640px]:px-[8px]"
	data-testid="message-list"
	tabindex="-1"
	role="region"
	aria-label="Message area"
>
	{#if searching}
		<div class="px-2 pb-3">
			<p class="text-sm/6 text-fg-secondary" data-testid="search-count">
				{results.length}
				{results.length === 1 ? 'result' : 'results'}
			</p>
			<ul
				class="mt-1 flex flex-wrap items-center gap-1.5 text-xs/5 text-fg-muted"
				aria-label="Search filters"
				data-testid="search-help"
			>
				<li>Filter by</li>
				{#each SEARCH_FILTERS as f (f)}
					<li class="rounded bg-surface-overlay px-1.5 py-0.5 font-mono text-fg-body">{f}</li>
				{/each}
			</ul>
		</div>
		<div class="space-y-1">
			{#each results as m (m.id)}
				{@const c = chatState.conversations.find((x) => x.id === m.conversation_id)}
				{@render rowFor(m, { where: c ? titleOf(c, ctx, ctx.actor) : undefined, open: true })}
			{:else}
				<p class="px-2 text-sm/6 text-fg-muted" data-testid="no-results">Nothing matches.</p>
			{/each}
		</div>
	{:else if view.type === 'mentions'}
		<div class="space-y-1">
			{#each bar.mentions as m (m.id)}
				{@const c = chatState.conversations.find((x) => x.id === m.conversation_id)}
				{@render rowFor(m, { where: c ? titleOf(c, ctx, ctx.actor) : undefined, open: true })}
			{:else}
				<p class="px-2 py-8 text-center text-sm/6 text-fg-muted">Nobody has mentioned you.</p>
			{/each}
		</div>
	{:else if view.type === 'threads'}
		<ul class="mx-auto max-w-3xl space-y-2" data-testid="threads-list">
			{#each bar.threads as t (t.root.id)}
				<li>
					<button
						type="button"
						class="w-full rounded-lg border border-line bg-tint/[0.03] p-3 text-left hover:bg-surface-raised"
						onclick={(event) => onopenthread(t.root, event.currentTarget)}
					>
						<span class="block text-xs/5 text-fg-muted"
							>{titleOf(t.conversation, ctx, ctx.actor)} · {nameOf(ctx, t.root.from)}</span
						>
						<span class="mt-0.5 block truncate text-sm/6 text-fg"
							>{t.root.body.trim()
								? t.root.body.split('\n')[0]
								: (t.root.attachment_meta?.[0]?.filename ??
									t.root.attachments?.[0] ??
									'Attachment')}</span
						>
						<span class="mt-1 block text-xs/5 text-brand-text"
							>{t.replies}
							{t.replies === 1 ? 'reply' : 'replies'}{#if t.new_replies}{' · ' +
									t.new_replies +
									' new'}{/if}</span
						>
					</button>
				</li>
			{:else}
				<li class="px-2 py-8 text-center text-sm/6 text-fg-muted">No threads with you in them.</li>
			{/each}
		</ul>
	{:else if conversation && convView}
		<div data-chat-feed-content>
			{#key conversation.id}
				<div role="log" aria-label="Messages" aria-live="polite" aria-relevant="additions">
					{#if outside}
						<NonMemberBar view={outside} {officeRunning} {onjoin} {onrequest} />
					{/if}
					{#each convView.shown as m, i (m.id)}
						{#if dayChanged(convView.shown, i, now)}
							{@const label = dayLabel(m.created_at, now)}
							{#if label === 'Today'}
								{#if i > 0}
									<div
										class="chat-day is-today"
										aria-hidden="true"
										data-testid="chat-day-today"
									></div>
								{/if}
							{:else}
								<div class="chat-day" aria-live="off" data-testid="chat-day-divider">
									<span class="chat-day-text">{label}</span>
								</div>
							{/if}
						{/if}
						{#if m.id === newAt}
							<div
								class="chat-new-rule my-2 flex items-center gap-x-3 px-2 text-xs/5 font-semibold"
								aria-live="off"
								data-testid="new-divider"
							>
								New
							</div>
						{/if}
						<div
							class={highlight === m.id ? 'rounded-md ring-2 ring-brand' : ''}
							aria-live={channelRowLive(m)}
						>
							{@render rowFor(m)}
						</div>
					{:else}
						{#if conversation.auto?.type === 'general'}
							<div
								class="mx-auto my-8 max-w-md rounded-lg border border-line bg-tint/[0.03] p-5 text-center"
								data-testid="welcome-card"
							>
								<h3 class="text-sm/6 font-semibold text-fg">Welcome to #general</h3>
								<p class="mt-1 text-sm/6 text-fg-secondary">
									Agents and people talk here. Agents post questions and updates that need someone.
									Everything else stays in Activity.
								</p>
							</div>
						{:else}
							<p class="px-2 py-8 text-center text-sm/6 text-fg-muted">No messages yet.</p>
						{/if}
					{/each}

					{#each convView.digests as g (g.member_id)}
						<div
							class="mt-2 rounded-md border border-line bg-tint/[0.03] px-3 py-2"
							data-testid="digest-row"
						>
							<button
								type="button"
								class="text-sm/6 font-semibold text-brand-text"
								aria-expanded={openDigest === g.member_id}
								onclick={() => (openDigest = openDigest === g.member_id ? undefined : g.member_id)}
								>Daily digest · {nameOf(ctx, g.member_id)} · {g.messages.length}
								{g.messages.length === 1 ? 'update' : 'updates'}</button
							>
							{#if openDigest === g.member_id}
								<div class="mt-1 space-y-1">
									{#each g.messages as m (m.id)}<div aria-live={channelRowLive(m)}>
											<MessageRow message={m} {ctx} rowData={rows.forMessage(m)} {now} readOnly />
										</div>{/each}
								</div>
							{/if}
						</div>
					{/each}
					{#if convView.muted.length}
						<div
							class="mt-2 rounded-md border border-line bg-tint/[0.03] px-3 py-2"
							data-testid="muted-row"
						>
							<button
								type="button"
								class="text-sm/6 font-semibold text-brand-text"
								aria-expanded={showMuted}
								onclick={() => (showMuted = !showMuted)}
								>{convView.muted.length} muted {convView.muted.length === 1
									? 'message'
									: 'messages'} ·
								{showMuted ? 'Hide' : 'Show'}</button
							>
							<span class="text-xs/5 text-fg-muted"> They still reach Activity.</span>
							{#if showMuted}<div class="mt-1 space-y-1">
									{#each convView.muted as m (m.id)}<div aria-live={channelRowLive(m)}>
											<MessageRow message={m} {ctx} rowData={rows.forMessage(m)} {now} readOnly />
										</div>{/each}
								</div>{/if}
						</div>
					{/if}
				</div>
			{/key}
			{@render undelivered()}
		</div>
	{/if}
</div>

<style>
	.chat-msgs-canvas {
		--chat-sticky-bg: var(--exec-bg, var(--surface));
	}
	:global(html[data-ui-theme='cozy']) .chat-msgs-canvas {
		--chat-sticky-bg: var(--cozy-work-canvas, var(--exec-bg, var(--surface)));
	}
	.chat-msgs-canvas [data-chat-feed-content] {
		padding-bottom: var(--chat-spacer, 0px);
	}
	/* Comfortable 72ch reading measure on the main stream so hover bands & action bars sit by the words. */
	.chat-msgs-canvas :global([data-testid='message']) {
		max-width: calc(72ch + 3.75rem);
	}
	/* Flush cut-message sticky author header: sits directly at the stream top (zero gap on Today)
	   or flush beneath a pinned older-day band; ::before paints edge-to-edge across the avatar gutter
	   without shifting the header box itself. */
	.chat-msgs-canvas :global([data-testid='message'].is-cut > [data-msg-hd]) {
		position: sticky;
		top: calc(var(--chat-band, 0px) - 12px);
		z-index: 2;
		padding-block: 6px;
	}
	.chat-msgs-canvas :global([data-testid='message'].is-cut > [data-msg-hd]::before) {
		content: '';
		position: absolute;
		inset-block: 0;
		inset-inline: -3.5rem -0.5rem;
		z-index: -1;
		pointer-events: none;
		background: color-mix(in srgb, var(--chat-sticky-bg) 96%, transparent);
		-webkit-backdrop-filter: blur(8px);
		backdrop-filter: blur(8px);
		box-shadow: 0 1px 0 var(--exec-border, var(--line-subtle));
	}
	@container (max-width: 10.765625rem) {
		.chat-msgs-canvas :global([data-testid='message'].is-cut > [data-msg-hd]::before) {
			inset-inline: -0.5rem;
		}
	}
	.chat-new-rule {
		color: var(--tone-accent-ink, var(--brand-text));
	}
	.chat-new-rule::before,
	.chat-new-rule::after {
		content: '';
		flex: 1 1 auto;
		border-block-start: 1px solid
			color-mix(in srgb, var(--tone-accent, var(--brand)) 60%, transparent);
	}
	.chat-new-rule::before {
		flex: 0 0 8px;
	}
	.chat-day {
		position: sticky;
		top: -12px;
		z-index: 3;
		display: flex;
		align-items: center;
		gap: 12px;
		margin: 8px -12px 4px;
		padding: 4px 12px;
		font-size: 0.75rem;
		line-height: 1.25rem;
		font-weight: 600;
		color: var(--exec-muted, var(--fg-muted));
	}
	@media (width <= 640px) {
		.chat-day {
			margin-inline: -8px;
		}
	}
	.chat-day::before,
	.chat-day::after {
		content: '';
		flex: 1 1 auto;
		border-block-start: 1px solid var(--exec-border, var(--line-subtle));
	}
	.chat-day.is-today {
		position: relative;
		top: auto;
		gap: 0;
	}
	.chat-day.is-today::after {
		display: none;
	}
	.chat-day:global(.is-stuck) {
		background: color-mix(in srgb, var(--chat-sticky-bg) 96%, transparent);
		-webkit-backdrop-filter: blur(8px);
		backdrop-filter: blur(8px);
		box-shadow: 0 1px 0 var(--exec-border, var(--line-subtle));
	}
	.chat-day:global(.is-past) {
		visibility: hidden;
	}
	.chat-day-text {
		flex: none;
	}
</style>
