<script lang="ts">
	import { resolve } from '$app/paths';
	import HeroIcon from '$lib/components/HeroIcon.svelte';
	import { icons } from '$lib/components/icons';
	import type { ChatView } from '$lib/modules/messaging/model';

	let {
		view,
		inboxCount,
		mentionsCount,
		unreadThreads,
		onselect
	}: {
		view: ChatView;
		inboxCount?: number;
		mentionsCount: number;
		unreadThreads: number;
		onselect: (v: ChatView) => void;
	} = $props();

	const item =
		'flex w-full items-start gap-x-[min(.75rem,12px)] rounded-md px-[min(.5rem,8px)] py-1.5 text-left text-sm/6 transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring motion-reduce:transition-none';
	const off = 'text-fg-secondary hover:bg-surface-raised hover:text-fg';
</script>

<ul class="flex flex-col gap-0.5">
	<li>
		<a
			href={resolve('/inbox')}
			class="{item} {off}"
			aria-label={inboxCount
				? `Inbox, ${inboxCount} ${inboxCount === 1 ? 'needs' : 'need'} you`
				: 'Inbox'}
			data-chat-nav-item
			data-testid="inbox-link"
		>
			<svg
				viewBox="0 0 24 24"
				fill="none"
				stroke="currentColor"
				stroke-width="1.5"
				aria-hidden="true"
				class="size-[min(1.5rem,32px)] shrink-0 text-current"
				><path d={icons.inbox} stroke-linecap="round" stroke-linejoin="round" /></svg
			>
			<span class="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
				<span
					class="max-w-full whitespace-normal [overflow-wrap:normal] [word-break:normal] {inboxCount
						? 'font-semibold text-fg'
						: ''}">Inbox</span
				>
				{#if inboxCount}<span
						class="t-amber shrink-0 rounded-full px-1.5 text-xs/5 font-semibold tabular-nums"
						aria-hidden="true"
						data-testid="inbox-count">{inboxCount}</span
					>{/if}
			</span>
		</a>
	</li>
	<li>
		<button
			type="button"
			class={[item, view.type === 'mentions' ? 'chat-nav-on font-medium text-fg' : off]}
			aria-current={view.type === 'mentions' ? 'true' : undefined}
			data-chat-nav-item
			data-testid="mentions-link"
			onclick={() => onselect({ type: 'mentions' })}
		>
			<HeroIcon class="size-[min(1.5rem,32px)] text-current" variant="outline" name="at-symbol" />
			<span class="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
				<span class="max-w-full whitespace-normal [overflow-wrap:normal] [word-break:normal]"
					>Mentions</span
				>
				{#if mentionsCount}<span class="shrink-0 text-xs/5 font-semibold text-fg-body tabular-nums"
						>{mentionsCount}</span
					>{/if}
			</span>
		</button>
	</li>
	<li>
		<button
			type="button"
			class={[item, view.type === 'threads' ? 'chat-nav-on font-medium text-fg' : off]}
			aria-current={view.type === 'threads' ? 'true' : undefined}
			data-chat-nav-item
			data-testid="threads-link"
			onclick={() => onselect({ type: 'threads' })}
		>
			<HeroIcon
				class="size-[min(1.5rem,32px)] text-current"
				variant="outline"
				name="chat-bubble-left-right"
			/>
			<span class="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
				<span class="max-w-full whitespace-normal [overflow-wrap:normal] [word-break:normal]"
					>Threads</span
				>
				{#if unreadThreads}<span class="shrink-0 text-xs/5 font-semibold text-fg-body tabular-nums"
						>{unreadThreads}</span
					>{/if}
			</span>
		</button>
	</li>
</ul>

<style>
	.chat-nav-on {
		background: var(--tone-accent-bg);
		color: var(--exec-ink);
		box-shadow: inset 0 0 0 1px var(--tone-accent-ring);
	}
</style>
