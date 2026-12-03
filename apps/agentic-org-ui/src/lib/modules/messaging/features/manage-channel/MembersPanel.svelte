<script lang="ts">
	import X from '@lucide/svelte/icons/x';
	import { Tooltip } from 'bits-ui';
	import { Button } from '$lib/components/ui/button';
	import { ALL_CHANNEL_OPS, type ChannelOps } from '$lib/modules/messaging/channel-edit';
	import type { ChatContext } from '$lib/modules/messaging/engine';
	import {
		muteOf,
		presenceOf as memberPresence,
		PRESENCE_WORD,
		titleOf
	} from '$lib/modules/messaging/model';
	import type { ChatState, Conversation, MuteMode } from '$lib/modules/messaging/types';
	import Avatar from '$lib/modules/messaging/components/Avatar.svelte';

	/** Who is in a conversation and how the owner hears from them (CHAT-11); channels people made can be edited here (CHAT-2). */
	let {
		conversation,
		ctx,
		chatState,
		sidebarInline = true,
		officeRunning = true,
		ops = ALL_CHANNEL_OPS,
		projectName,
		onclose,
		onmute,
		onrename,
		onaddpeople,
		onremove,
		onarchive,
		onmessage
	}: {
		conversation: Conversation;
		ctx: ChatContext;
		chatState: ChatState;
		/** Whether the conversation list occupies its inline 256px column. */
		sidebarInline?: boolean;
		officeRunning?: boolean;
		/** The channel edits the chat API can perform; the others are not offered. */
		ops?: ChannelOps;
		/** What an automatic channel follows, in words: "the Atlas project". */
		projectName: (c: Conversation) => string | undefined;
		onclose: () => void;
		onmute: (memberId: string, mode: MuteMode) => void;
		onrename: () => void;
		onaddpeople: () => void;
		onremove: (memberId: string) => void;
		onarchive: () => void;
		onmessage?: (memberId: string) => void;
	} = $props();

	const members = $derived(
		conversation.members.map((id) => ctx.members.find((m) => m.id === id)).filter((m) => !!m)
	);
	const follows = $derived(projectName(conversation));
	const editable = $derived(
		conversation.kind === 'channel' && !conversation.auto && !conversation.archived
	);
	const MODES: { id: MuteMode; label: string }[] = [
		{ id: 'none', label: 'All messages' },
		{ id: 'digest', label: 'Daily digest' },
		{ id: 'muted', label: 'Muted' }
	];
	let closeButton = $state<HTMLButtonElement | HTMLAnchorElement | null>(null);
	export function focusClose() {
		closeButton?.focus({ preventScroll: true });
		closeButton?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
	}
</script>

<aside
	data-chat-panel
	class="absolute inset-y-0 right-0 {sidebarInline
		? 'left-[256px]'
		: 'left-0'} z-30 flex h-full min-w-0 shrink-0 flex-col shadow-xl min-[1280px]:static min-[1280px]:w-[384px] min-[1280px]:shadow-none border-l border-line bg-surface"
	aria-label="Members"
	data-testid="members-panel"
>
	<div class="flex items-center justify-between gap-3 border-b border-line px-4 py-3">
		<h2 class="min-w-0 text-sm/6 font-semibold break-words text-fg">
			{titleOf(conversation, ctx, ctx.actor)}
			<span class="font-normal text-fg-muted"
				>· {members.length} {members.length === 1 ? 'member' : 'members'}</span
			>
		</h2>
		<Tooltip.Provider delayDuration={150}>
			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<Button
							{...props}
							type="button"
							variant="ghost"
							size="icon-sm"
							class="size-9 scroll-mt-16 [@media(pointer:coarse)]:size-11 [@media(width<=720px)]:size-11"
							aria-label="Close members"
							bind:ref={closeButton}
							onclick={onclose}><X aria-hidden="true" /></Button
						>
					{/snippet}
				</Tooltip.Trigger>
				<Tooltip.Portal>
					<Tooltip.Content
						side="bottom"
						sideOffset={6}
						class="z-50 rounded-md bg-surface-overlay px-2.5 py-1 text-xs/5 font-medium text-fg shadow-md ring-1 ring-line"
						>Close members</Tooltip.Content
					>
				</Tooltip.Portal>
			</Tooltip.Root>
		</Tooltip.Provider>
	</div>
	<div class="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 py-3">
		{#if follows}<p
				class="rounded-md bg-surface-raised px-3 py-2 text-sm/6 text-fg-secondary ring-1 ring-line ring-inset"
			>
				This channel follows {follows}: its members and name change with it.
			</p>{/if}
		<ul class="flex flex-col gap-3">
			{#each members as m (m.id)}
				{@const status = memberPresence(chatState, m)}
				<li
					class="flex items-center gap-x-3 max-[640px]:flex-wrap max-[640px]:gap-y-2"
					data-testid="member-row"
				>
					<Avatar name={m.name} kind={m.kind} presence={status} />
					<div class="min-w-0 flex-1 max-[640px]:basis-[200px]">
						<p class="truncate text-sm/6 font-semibold text-fg">
							{m.name}{#if m.id === ctx.actor}<span class="ml-1 font-normal text-fg-muted"
									>(you)</span
								>{/if}
						</p>
						<p class="text-xs/5 break-words text-fg-muted">
							{m.kind === 'agent' ? 'Agent' : m.owner ? 'Owner' : 'Person'}{#if status}{' · ' +
									PRESENCE_WORD[status]}{/if} · @{m.handle}
						</p>
					</div>
					{#if m.kind === 'agent' && conversation.kind !== 'dm'}
						<label class="sr-only" for="mute-{m.id}">How you hear from {m.name} here</label>
						<select
							disabled={!officeRunning}
							id="mute-{m.id}"
							class="rounded-md bg-surface-sunken disabled:opacity-50 px-2 py-1 text-xs/5 text-fg outline-1 -outline-offset-1 outline-line"
							value={muteOf(chatState, conversation.id, m.id)}
							onchange={(e) => onmute(m.id, e.currentTarget.value as MuteMode)}
							data-testid="mute-select"
						>
							{#each MODES as o (o.id)}<option value={o.id}>{o.label}</option>{/each}
						</select>
					{/if}
					{#if onmessage && m.id !== ctx.actor && !m.former && conversation.kind !== 'dm'}
						<Button
							type="button"
							variant="ghost"
							size="xs"
							class="min-h-9 max-[639px]:min-h-11 [@media(pointer:coarse)]:min-h-11"
							disabled={!officeRunning}
							data-testid="member-dm-btn"
							aria-label="Message {m.name}"
							onclick={() => onmessage(m.id)}>Message</Button
						>
					{/if}
					{#if editable && ops.removeMember && !m.owner}
						<Button
							type="button"
							variant="ghost"
							size="xs"
							class="min-h-9 max-[639px]:min-h-11 [@media(pointer:coarse)]:min-h-11"
							disabled={!officeRunning}
							aria-label="Remove {m.name} from the channel"
							onclick={() => onremove(m.id)}>Remove</Button
						>
					{/if}
				</li>
			{/each}
		</ul>
		{#if editable && (ops.addMember || ops.rename || ops.archive)}
			<div class="flex flex-wrap gap-2">
				{#if ops.addMember}<Button
						type="button"
						size="sm"
						variant="outline"
						class="min-h-9 max-[639px]:min-h-11 [@media(pointer:coarse)]:min-h-11"
						disabled={!officeRunning}
						onclick={onaddpeople}>Add people…</Button
					>{/if}
				{#if ops.rename}<Button
						type="button"
						size="sm"
						variant="outline"
						class="min-h-9 max-[639px]:min-h-11 [@media(pointer:coarse)]:min-h-11"
						disabled={!officeRunning}
						onclick={onrename}>Rename…</Button
					>{/if}
				{#if ops.archive}<Button
						type="button"
						size="sm"
						variant="outline"
						class="min-h-9 max-[639px]:min-h-11 [@media(pointer:coarse)]:min-h-11"
						disabled={!officeRunning}
						onclick={onarchive}>Archive</Button
					>{/if}
			</div>
		{/if}
		<p class="text-xs/5 text-fg-muted">
			Muting keeps an agent's messages out of this conversation. They still reach Activity.
		</p>
	</div>
</aside>
