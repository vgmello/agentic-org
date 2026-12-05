<!--
  @component
  Conversation Files side panel listing every canonical attachment posted in the conversation,
  newest first, with source message jump and unified AttachmentGallery preview/download.
-->
<script lang="ts">
	import X from '@lucide/svelte/icons/x';
	import { mergeProps } from 'bits-ui';
	import AttachmentGallery from '$lib/components/attachments/AttachmentGallery.svelte';
	import { Button } from '$lib/components/ui/button';
	import * as Tooltip from '$lib/components/ui/tooltip';
	import type { ChatContext } from '$lib/modules/messaging/engine';
	import { clockTime, dayLabel, nameOf, titleOf } from '$lib/modules/messaging/model';
	import type { Conversation } from '$lib/modules/messaging/types';
	import type { ConversationFileEntry } from './chat-header-model';

	let {
		conversation,
		ctx,
		files,
		now,
		sidebarInline = true,
		onclose,
		onshow
	}: {
		conversation: Conversation;
		ctx: ChatContext;
		files: ConversationFileEntry[];
		now: string;
		sidebarInline?: boolean;
		onclose: () => void;
		onshow: (messageId: string) => void;
	} = $props();

	let closeButton = $state<HTMLButtonElement | HTMLAnchorElement | null>(null);
	export function focusClose() {
		closeButton?.focus({ preventScroll: true });
		closeButton?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
	}
</script>

<aside
	id="chat-files-panel"
	data-chat-panel
	class="absolute inset-y-0 right-0 {sidebarInline
		? 'left-[256px]'
		: 'left-0'} z-30 flex h-full min-w-0 shrink-0 flex-col border-l border-line bg-surface shadow-xl min-[1280px]:static min-[1280px]:w-[384px] min-[1280px]:shadow-none"
	aria-label="Files"
	data-testid="files-panel"
>
	<div class="flex items-center justify-between gap-3 border-b border-line px-4 py-3">
		<h2 class="min-w-0 text-sm/6 font-semibold break-words text-fg">
			Files
			<span class="font-normal text-fg-muted">
				in {titleOf(conversation, ctx, ctx.actor)} · {files.length}
			</span>
		</h2>
		<Tooltip.Provider delayDuration={150} ignoreNonKeyboardFocus>
			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<Button
							{...mergeProps(props, { onclick: onclose })}
							type="button"
							variant="ghost"
							size="icon-sm"
							class="size-9 scroll-mt-16 [@media(pointer:coarse)]:size-11 [@media(width<=720px)]:size-11"
							aria-label="Close files"
							bind:ref={closeButton}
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
						Close files
					</Tooltip.Content>
				</Tooltip.Portal>
			</Tooltip.Root>
		</Tooltip.Provider>
	</div>
	<ul role="list" class="min-h-0 flex-1 divide-y divide-line-subtle overflow-y-auto">
		{#each files as entry (entry.id)}
			<li class="flex flex-col gap-2 px-4 py-3" data-testid="file-row">
				<p class="text-xs/5 text-fg-muted">
					<span class="font-semibold text-fg">{nameOf(ctx, entry.senderId)}</span> · {dayLabel(
						entry.createdAt,
						now
					)}
					{clockTime(entry.createdAt)}{#if entry.inThread}
						&nbsp;· in a thread{/if}
				</p>
				<AttachmentGallery attachments={[entry.attachment]} compact />
				<div class="flex flex-wrap gap-x-3">
					<button
						type="button"
						class="min-h-8 text-xs/5 font-semibold text-brand-text hover:text-brand-text-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus [@media(pointer:coarse)]:min-h-11 [@media(width<=639px)]:min-h-11"
						onclick={() => onshow(entry.messageId)}
					>
						Show in conversation
					</button>
				</div>
			</li>
		{:else}
			<li class="px-4 py-8 text-center text-sm/6 text-fg-muted">
				No files here yet. Attach images and files from the composer.
			</li>
		{/each}
	</ul>
</aside>
