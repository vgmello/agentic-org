<script lang="ts">
	import ImageIcon from '@lucide/svelte/icons/image';
	import Paperclip from '@lucide/svelte/icons/paperclip';
	import { resolve } from '$app/paths';
	import {
		buildAttachmentRefLookup,
		type AttachmentRefTarget
	} from '$lib/components/attachments/ref-tokens';
	import type { AttachmentMeta } from '$lib/platform/http/attachments';
	import { openPersonOnClick } from '$lib/platform/workspace/person-panel.svelte';
	import { markdown, type Inline } from '../markdown';
	import type { ChatMember } from '../rules';

	/**
	 * A message's text, drawn from the safe Markdown tree: text nodes only, links for http(s),
	 * work-item chips, `@member` links, `#channel` links, and interactive `[Image 1]`/`[File 1]` chips.
	 */
	let {
		body,
		members = [],
		channels = [],
		attachments = [],
		activeAttachmentRef = null,
		onselectchannel,
		onAttachmentRefHover,
		onOpenImageAttachment,
		onDownloadFileAttachment
	}: {
		body: string;
		members?: readonly ChatMember[];
		channels?: readonly { id: string; name?: string }[];
		attachments?: readonly AttachmentMeta[];
		activeAttachmentRef?: string | null;
		onselectchannel?: (id: string) => void;
		onAttachmentRefHover?: (label: string | null) => void;
		onOpenImageAttachment?: (imageIndex: number, opener: HTMLButtonElement) => void;
		onDownloadFileAttachment?: (attachment: AttachmentMeta) => void;
	} = $props();

	const blocks = $derived(markdown(body));
	const attLookup = $derived(buildAttachmentRefLookup(attachments));
	const chipClass =
		'rounded bg-surface-overlay px-1.5 py-0.5 font-mono text-xs font-semibold text-fg-bright';
	const focusRing =
		'focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-brand-text';
	const memberOf = (handle: string) => {
		const h = handle.toLowerCase();
		return members.find((m) => m.handle.toLowerCase() === h);
	};
	const channelOf = (name: string) => {
		const n = name.toLowerCase();
		return channels.find((c) => c.name?.toLowerCase() === n);
	};

	function handleChannelClick(event: MouseEvent, channelId: string) {
		if (!onselectchannel) return;
		if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) {
			return;
		}
		event.preventDefault();
		onselectchannel(channelId);
	}

	function activateRef(target: AttachmentRefTarget, button: HTMLButtonElement) {
		if (target.kind === 'image') onOpenImageAttachment?.(target.imageIndex, button);
		else onDownloadFileAttachment?.(target.attachment);
	}
</script>

{#snippet inl(items: Inline[])}
	{#each items as i, k (k)}
		{#if i.t === 'text'}{i.text}{:else if i.t === 'bold'}<strong class="font-semibold text-fg"
				>{@render inl(i.children)}</strong
			>{:else if i.t === 'italic'}<em>{@render inl(i.children)}</em>{:else if i.t === 'code'}<code
				class="rounded bg-surface-overlay px-1 py-0.5 font-mono text-xs text-fg-bright"
				>{i.text}</code
			>{:else if i.t === 'link'}<a
				href={i.href}
				target="_blank"
				rel="noopener noreferrer"
				class="text-brand-text underline underline-offset-2 hover:text-brand-text-strong"
				title={i.host ? `Opens ${i.host}` : undefined}>{i.text}</a
			>{#if i.host}<span class="text-xs text-warning-text-strong" data-testid="link-host"
					>{' (opens ' + i.host + ')'}</span
				>{/if}{:else if i.t === 'chip'}{#if i.work}<a
					href={resolve(`/work/${encodeURIComponent(i.ref)}` as '/')}
					class="{chipClass} hover:underline {focusRing}"
					data-testid="item-chip">{i.ref}</a
				>{:else}<span class={chipClass} data-testid="item-chip">{i.ref}</span
				>{/if}{:else if i.t === 'mention'}{@const who = memberOf(i.handle)}{#if who}<a
					href={resolve(`/members/${encodeURIComponent(who.id)}` as '/teams/members')}
					data-person={who.id}
					onclick={(event) => openPersonOnClick(event, who.id)}
					class="rounded bg-primary/20 px-1 font-medium text-brand-text-strong hover:underline {focusRing}"
					data-testid="mention">@{i.handle}</a
				>{:else}<span
					class="rounded bg-primary/20 px-1 font-medium text-brand-text-strong"
					data-testid="mention">@{i.handle}</span
				>{/if}{:else if i.t === 'channel'}{@const chan = channelOf(i.name)}{#if chan}<a
					href={resolve(`/chat?c=${encodeURIComponent(chan.id)}` as '/chat')}
					data-testid="channel-link"
					data-channel-id={chan.id}
					onclick={(event) => handleChannelClick(event, chan.id)}
					class="rounded bg-primary/15 px-1 font-medium text-brand-text-strong hover:underline {focusRing}"
					>#{chan.name}</a
				>{:else}#{i.name}{/if}{:else if i.t === 'att_ref'}{@const target = attLookup.get(
				i.label
			)}{#if target}<button
					type="button"
					class="chat-ref-chip inline-flex cursor-pointer items-center gap-1 rounded px-1.5 text-[0.92em]/snug font-semibold whitespace-nowrap align-baseline transition-colors motion-reduce:transition-none {focusRing} {activeAttachmentRef ===
					i.label
						? 'is-ref-hit'
						: ''}"
					data-testid="attachment-ref-chip"
					data-ref={i.label}
					data-ref-kind={target.kind}
					aria-label={target.kind === 'image'
						? `${i.label}: ${target.attachment.title || target.attachment.filename}. Open image`
						: `${i.label}: ${target.attachment.title || target.attachment.filename}. Download file`}
					onpointerenter={() => onAttachmentRefHover?.(i.label)}
					onpointerleave={() => onAttachmentRefHover?.(null)}
					onfocus={() => onAttachmentRefHover?.(i.label)}
					onblur={() => onAttachmentRefHover?.(null)}
					onclick={(event) => activateRef(target, event.currentTarget)}
				>
					{#if target.kind === 'image'}
						<ImageIcon class="size-3.5 shrink-0" aria-hidden="true" />
					{:else}
						<Paperclip class="size-3.5 shrink-0" aria-hidden="true" />
					{/if}
					<span>{i.label}</span>
				</button>{:else}[{i.label}]{/if}{/if}
	{/each}
{/snippet}

<div class="space-y-2 text-sm/6 text-fg-body [overflow-wrap:anywhere]">
	{#each blocks as b, k (k)}
		{#if b.t === 'p'}
			<p class="whitespace-pre-wrap">{@render inl(b.inline)}</p>
		{:else if b.t === 'h'}
			<svelte:element
				this={`h${b.level + 2}`}
				data-md-heading={b.level}
				class={b.level === 1
					? 'pt-1 text-base/6 font-semibold tracking-tight text-fg first:pt-0'
					: b.level === 2
						? 'pt-1 text-[0.9375rem]/6 font-semibold text-fg first:pt-0'
						: b.level === 3
							? 'pt-0.5 text-sm/5 font-semibold text-fg first:pt-0'
							: 'pt-0.5 text-xs/5 font-semibold text-fg-secondary first:pt-0'}
			>
				{@render inl(b.inline)}
			</svelte:element>
		{:else if b.t === 'quote'}
			<blockquote class="border-l-2 border-line-strong pl-3 whitespace-pre-wrap text-fg-secondary">
				{@render inl(b.inline)}
			</blockquote>
		{:else if b.t === 'ul'}
			<ul class="list-disc space-y-0.5 pl-5">
				{#each b.items as item, j (j)}<li>{@render inl(item)}</li>{/each}
			</ul>
		{:else if b.t === 'ol'}
			<ol class="list-decimal space-y-0.5 pl-5">
				{#each b.items as item, j (j)}<li>{@render inl(item)}</li>{/each}
			</ol>
		{:else if b.t === 'hr'}
			<hr class="border-line-subtle" />
		{:else}
			<pre
				data-lang={b.lang}
				class="overflow-x-auto rounded-md bg-shade/30 p-3 font-mono text-xs/5 text-fg-bright">{b.text}</pre>
		{/if}
	{/each}
</div>

<style>
	.chat-ref-chip {
		color: var(--tone-accent-ink);
		background: var(--tone-accent-bg);
		box-shadow: inset 0 0 0 1px transparent;
	}
	.chat-ref-chip:hover,
	.chat-ref-chip.is-ref-hit {
		box-shadow: inset 0 0 0 1px var(--tone-accent-ring);
		background: color-mix(in srgb, var(--tone-accent-bg) 75%, var(--tone-accent-ring) 25%);
	}
</style>
