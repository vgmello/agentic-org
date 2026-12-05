<script lang="ts">
	import type { Snippet } from 'svelte';
	import { Tooltip, mergeProps } from 'bits-ui';
	import X from '@lucide/svelte/icons/x';
	import { Button } from '$lib/components/ui/button';
	import type { ChatContext } from '$lib/modules/messaging/engine';
	import { composerState, titleOf } from '$lib/modules/messaging/model';
	import type {
		ChatMessage,
		ChatState,
		ComposerSendOptions,
		Conversation,
		MuteMode,
		QuestionAnswer,
		Reaction
	} from '$lib/modules/messaging/types';
	import Composer from '$lib/modules/messaging/features/send-message/Composer.svelte';
	import MessageRow from '../../components/MessageRow.svelte';
	import type { MessageRows } from '../../row-data';
	import { useDraftStore } from '../../drafts/context';
	import {
		THREAD_PANEL_DEFAULT_WIDTH,
		THREAD_PANEL_MIN_WIDTH,
		clampPanelWidth,
		computeMaxPanelWidth,
		readPanelWidth,
		writePanelWidth
	} from '../../panel-width';
	import PanelResizeHandle from './PanelResizeHandle.svelte';

	/** A thread on the right (CHAT-8): the message, its replies, and a box that can also send to the conversation. */
	let {
		root,
		conversation,
		ctx,
		chatState,
		rows,
		active,
		onmenu,
		sidebarInline = true,
		now,
		officeRunning,
		cannotRun = [],
		readOnly = false,
		onclose,
		undelivered,
		onsend,
		onreact,
		onturn,
		onmute,
		onpin,
		onanswer,
		onaccept,
		onhandback,
		onwithdraw
	}: {
		root: ChatMessage;
		conversation: Conversation;
		ctx: ChatContext;
		chatState: ChatState;
		rows: MessageRows;
		active: (message: ChatMessage) => boolean;
		onmenu: (message: ChatMessage, open: boolean, opener: HTMLElement) => void;
		/** Whether the conversation list occupies its inline 256px column. */
		sidebarInline?: boolean;
		now: string;
		officeRunning: boolean;
		cannotRun?: readonly string[];
		/** The bridge preview: asks to the owner and approvals are read-only, and nothing is posted. */
		readOnly?: boolean;
		onclose: () => void;
		undelivered?: Snippet;
		onsend: (
			text: string,
			options: ComposerSendOptions
		) => Promise<boolean | void> | boolean | void;
		onreact: (m: ChatMessage, r: Reaction) => void;
		onturn: (m: ChatMessage, into: 'bug' | 'request' | 'task', opener: HTMLElement) => void;
		onmute: (m: ChatMessage, mode: MuteMode) => void;
		onpin?: (m: ChatMessage) => void;
		onanswer: (
			m: ChatMessage,
			answer: {
				option_id?: string;
				text?: string;
				answers?: QuestionAnswer[];
				attachment_ids?: readonly string[];
			}
		) => Promise<void> | void;
		onaccept: (m: ChatMessage) => Promise<void> | void;
		onhandback?: (m: ChatMessage, reason: string) => Promise<void> | void;
		onwithdraw?: (m: ChatMessage, reason: string) => Promise<void> | void;
	} = $props();

	const draftStore = useDraftStore();
	const threadId = $derived(root.id);
	const drafts = $derived(draftStore.forThread(threadId));
	const replies = $derived(rows.forMessage(root).replies);
	const compose = $derived(composerState(chatState, ctx, conversation, officeRunning, cannotRun));
	const title = $derived(titleOf(conversation, ctx, ctx.actor));
	let closeButton = $state<HTMLButtonElement | HTMLAnchorElement | null>(null);
	let headingEl = $state<HTMLHeadingElement | null>(null);
	let closeTipOpen = $state(false);
	let suppressCloseTip = false;
	let preferredWidth = $state(readPanelWidth() ?? THREAD_PANEL_DEFAULT_WIDTH);
	let maxPanelWidth = $state(Math.max(THREAD_PANEL_DEFAULT_WIDTH, 640));
	const effectiveWidth = $derived(clampPanelWidth(preferredWidth, maxPanelWidth));

	function measureFrameBounds(aside: HTMLElement) {
		const update = () => {
			const frame = aside.closest<HTMLElement>('.chat-frame');
			if (!frame) return;
			const nav = frame.querySelector<HTMLElement>(':scope > nav, :scope > [data-chat-sidebar]');
			const sidebarW = sidebarInline ? (nav?.offsetWidth ?? 256) : 0;
			maxPanelWidth = Math.max(
				THREAD_PANEL_MIN_WIDTH,
				computeMaxPanelWidth(frame.clientWidth, sidebarW)
			);
		};
		update();
		if (typeof ResizeObserver === 'undefined') return;
		const frame = aside.closest<HTMLElement>('.chat-frame');
		if (!frame) return;
		const ro = new ResizeObserver(update);
		ro.observe(frame);
		return () => ro.disconnect();
	}
	export function focusClose() {
		suppressCloseTip = true;
		closeTipOpen = false;
		closeButton?.focus({ preventScroll: true });
		closeButton?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
	}
	export function focusHeading() {
		headingEl?.focus({ preventScroll: true });
		headingEl?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
	}
	function handleCloseTipChange(next: boolean) {
		if (next && suppressCloseTip) {
			closeTipOpen = false;
			return;
		}
		closeTipOpen = next;
	}
</script>

<aside
	{@attach measureFrameBounds}
	data-chat-panel
	style:--chat-panel-w="{effectiveWidth}px"
	class="thread absolute inset-y-0 right-0 {sidebarInline
		? 'left-[256px]'
		: 'left-0'} z-30 flex h-full min-w-0 shrink-0 flex-col overflow-y-auto border-l border-line bg-surface shadow-xl min-[1280px]:relative min-[1280px]:left-auto min-[1280px]:w-[var(--chat-panel-w,384px)] min-[1280px]:overflow-visible min-[1280px]:border-l-0 min-[1280px]:shadow-none"
	aria-labelledby="chat-thread-title"
	data-testid="thread-panel"
>
	<PanelResizeHandle
		width={effectiveWidth}
		maxWidth={maxPanelWidth}
		onresize={(next) => (preferredWidth = next)}
		oncommit={(next) => {
			preferredWidth = next;
			writePanelWidth(next);
		}}
	/>
	<header
		class="side-panel-header flex items-center justify-between gap-3 border-b border-line px-4 py-2"
	>
		<h2
			id="chat-thread-title"
			bind:this={headingEl}
			tabindex="-1"
			class="thread-title flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 rounded-sm text-sm/6 font-semibold break-words text-fg focus:outline-2 focus:outline-solid focus:outline-offset-2 focus:outline-focus focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-focus"
		>
			<span>Thread</span>
			<span class="min-w-0 text-[0.8125rem]/5 font-normal break-words text-fg-muted">{title}</span>
		</h2>
		<Tooltip.Provider delayDuration={200} ignoreNonKeyboardFocus>
			<Tooltip.Root bind:open={closeTipOpen} onOpenChange={handleCloseTipChange}>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<Button
							{...mergeProps(props, {
								onblur: () => {
									suppressCloseTip = false;
								},
								onpointerenter: () => {
									suppressCloseTip = false;
								}
							})}
							type="button"
							variant="ghost"
							size="icon-sm"
							class="scroll-mt-16"
							aria-label="Close thread"
							bind:ref={closeButton}
							onclick={onclose}><X aria-hidden="true" /></Button
						>
					{/snippet}
				</Tooltip.Trigger>
				<Tooltip.Portal>
					<Tooltip.Content
						side="left"
						sideOffset={6}
						class="z-60 rounded-md border border-line-strong bg-popover px-2 py-1 text-xs/5 font-medium text-popover-foreground shadow-md"
					>
						Close thread
					</Tooltip.Content>
				</Tooltip.Portal>
			</Tooltip.Root>
		</Tooltip.Provider>
	</header>
	<div
		class="flex min-h-16 flex-1 flex-col gap-1 overflow-y-auto px-2 py-3 [@media(width<=640px)]:px-[8px]"
		data-focus-scope
	>
		{#key threadId}
			<div
				class="flex flex-col gap-1"
				role="log"
				aria-label="Thread messages"
				aria-live="polite"
				aria-relevant="additions"
			>
				<MessageRow
					active={active(root)}
					{onmenu}
					message={root}
					{ctx}
					rowData={rows.forMessage(root)}
					{now}
					{readOnly}
					{officeRunning}
					inThread
					askDraftFor={drafts.ask}
					{onreact}
					{onturn}
					{onmute}
					{onpin}
					{onanswer}
					{onaccept}
					{onhandback}
					{onwithdraw}
				/>
				<p
					class="flex items-center gap-2 px-2 pt-2 text-xs/5 font-medium text-fg-muted tabular-nums"
					aria-live="off"
					data-testid="thread-count"
				>
					<span>{replies.length} {replies.length === 1 ? 'reply' : 'replies'}</span>
					<span class="h-px flex-1 bg-line" aria-hidden="true"></span>
				</p>
				{#each replies as r (r.id)}
					<MessageRow
						active={active(r)}
						{onmenu}
						message={r}
						{ctx}
						rowData={rows.forMessage(r)}
						{now}
						{readOnly}
						{officeRunning}
						inThread
						askDraftFor={drafts.ask}
						{onreact}
						{onturn}
						{onmute}
						{onpin}
						{onanswer}
						{onaccept}
						{onhandback}
						{onwithdraw}
					/>
				{/each}
			</div>
		{/key}
		{@render undelivered?.()}
	</div>
	<Composer
		placeholder="Reply in thread"
		canWrite={compose.canWrite && !readOnly}
		note={compose.note}
		{cannotRun}
		{conversation}
		{ctx}
		resetKey="thread:{root.id}"
		draft={drafts.reply}
		alsoIn={title || undefined}
		{onsend}
	/>
</aside>

<style>
	.side-panel-header {
		min-block-size: calc(var(--control-height, 36px) + 16px);
	}
	:global(html[data-ui-theme='cozy']) .thread .side-panel-header {
		background: transparent;
	}
</style>
