<!--
  @component
  Splits AttachmentMeta[] into a responsive raster-image thumbnail grid (click -> ImageLightbox)
  and a compact list of DocumentAttachmentChip items.
-->
<script lang="ts">
	import { tick } from 'svelte';
	import { toast } from 'svelte-sonner';
	import { cn } from '$lib/utils.js';
	import RotateCw from '@lucide/svelte/icons/rotate-cw';
	import type { AttachmentMeta } from '$lib/platform/http/attachments';
	import { toAppError } from '$lib/proto';
	import { useAttachmentOrgId } from './context';
	import AttachmentImage, { type AttachmentImageStatus } from './AttachmentImage.svelte';
	import DocumentAttachmentChip from './DocumentAttachmentChip.svelte';
	import ImageLightbox from './ImageLightbox.svelte';
	import { isRasterImage, triggerAttachmentDownload } from './model';

	let {
		attachments,
		organizationId,
		compact = false,
		lazy = false,
		showRefLabels = false,
		activeRef = null,
		onRefHover
	}: {
		attachments: readonly AttachmentMeta[];
		organizationId?: string;
		compact?: boolean;
		lazy?: boolean;
		showRefLabels?: boolean;
		activeRef?: string | null;
		onRefHover?: (label: string | null) => void;
	} = $props();

	const getAmbientOrgId = useAttachmentOrgId();
	const orgId = $derived(organizationId ?? getAmbientOrgId?.() ?? '');
	const images = $derived(attachments.filter((item) => isRasterImage(item.mime_type)));
	const documents = $derived(attachments.filter((item) => !isRasterImage(item.mime_type)));

	const gridClass = $derived(
		images.length === 1
			? 'grid max-w-sm grid-cols-1 gap-2'
			: images.length === 2
				? 'grid max-w-lg grid-cols-2 gap-2'
				: 'grid max-w-2xl grid-cols-2 gap-2 sm:grid-cols-3'
	);

	let lightboxOpen = $state(false);
	let lightboxIndex = $state(0);
	let lightboxOpener = $state<HTMLElement | null>(null);
	let lightboxTile: HTMLElement | null = null;
	let imageStatuses = $state<Record<string, AttachmentImageStatus>>({});
	let retryTokens = $state<Record<string, number>>({});

	function openLightbox(index: number, button: HTMLElement) {
		lightboxIndex = index;
		lightboxOpener = button;
		lightboxTile = button.parentElement;
		lightboxOpen = true;
	}

	/** Open the lightbox from an inline `[Image N]` chip, returning focus to that chip on close. */
	export function openImage(index: number, opener: HTMLElement): void {
		if (index < 0 || index >= images.length) return;
		openLightbox(index, opener);
	}

	const downloadingFileIds: Record<string, true> = {};

	/** Trigger authenticated download from an inline `[File N]` chip. */
	export async function downloadFile(attachment: AttachmentMeta): Promise<void> {
		if (!orgId || downloadingFileIds[attachment.id]) return;
		downloadingFileIds[attachment.id] = true;
		try {
			await triggerAttachmentDownload(orgId, attachment.id, attachment.filename);
		} catch (err) {
			toast.error(toAppError(err).message || `Could not download ${attachment.filename}.`);
		} finally {
			delete downloadingFileIds[attachment.id];
		}
	}

	function lightboxFallbackFocus() {
		return (
			lightboxTile?.querySelector<HTMLButtonElement>(
				'[data-testid="attachment-image-retry"], [data-testid="attachment-image-trigger"]'
			) ?? null
		);
	}

	function setImageStatus(id: string, status: AttachmentImageStatus) {
		if (imageStatuses[id] === status) return;
		imageStatuses = { ...imageStatuses, [id]: status };
	}

	async function retryImage(id: string, button: HTMLButtonElement) {
		const tile = button.closest('[data-testid="attachment-image-tile"]');
		retryTokens = { ...retryTokens, [id]: (retryTokens[id] ?? 0) + 1 };
		await tick();
		tile?.querySelector<HTMLButtonElement>('[data-testid="attachment-image-trigger"]')?.focus();
	}

	function watchRefHover(label: string, enabled: boolean) {
		return (node: HTMLElement) => {
			if (!enabled) return;
			const enter = () => onRefHover?.(label);
			const leave = () => onRefHover?.(null);
			const focusOut = (event: FocusEvent) => {
				if (!(event.relatedTarget instanceof Node && node.contains(event.relatedTarget))) {
					onRefHover?.(null);
				}
			};
			node.addEventListener('pointerenter', enter);
			node.addEventListener('pointerleave', leave);
			node.addEventListener('focusin', enter);
			node.addEventListener('focusout', focusOut);
			return () => {
				node.removeEventListener('pointerenter', enter);
				node.removeEventListener('pointerleave', leave);
				node.removeEventListener('focusin', enter);
				node.removeEventListener('focusout', focusOut);
			};
		};
	}
</script>

{#if images.length > 0}
	<div class="mt-1.5 {gridClass}" data-testid="attachment-image-grid">
		{#each images as img, idx (img.id)}
			{@const label = img.title || img.filename}
			{@const refLabel = `Image ${idx + 1}`}
			{@const refHit = activeRef === refLabel}
			{@const status = imageStatuses[img.id]}
			{@const single = images.length === 1}
			{@const thumbnailHeight = single ? (compact ? 'h-40' : 'h-64') : 'h-32'}
			<div
				{@attach watchRefHover(refLabel, showRefLabels)}
				class="chat-att-tile group relative rounded-md border border-line bg-surface-raised transition-colors hover:border-line-strong motion-reduce:transition-none {refHit
					? 'is-ref-hit'
					: ''}"
				data-testid="attachment-image-tile"
				data-ref={showRefLabels ? refLabel : undefined}
			>
				<AttachmentImage
					attachment={img}
					{organizationId}
					retryable={false}
					{lazy}
					retryToken={retryTokens[img.id] ?? 0}
					onStatusChange={(next) => setImageStatus(img.id, next)}
					class={cn(
						'w-full',
						lazy && thumbnailHeight,
						(status === 'error' || showRefLabels) && 'rounded-b-none'
					)}
					imgClass={cn(
						'w-full',
						lazy && 'h-full',
						single && !lazy && (compact ? 'max-h-40' : 'max-h-64'),
						!single && (lazy ? 'object-cover' : 'h-32 object-cover')
					)}
				/>
				{#if showRefLabels}
					<div
						class="flex items-center gap-1.5 rounded-b-md border-t border-line bg-surface-sunken/70 px-2 py-1 text-xs/4"
						aria-hidden="true"
					>
						<span
							class="chat-att-tag shrink-0 rounded px-1.5 text-[11px]/4 font-semibold whitespace-nowrap"
							data-testid="attachment-ref-tag">{refLabel}</span
						>
						<span class="min-w-0 truncate text-fg-secondary">{label}</span>
					</div>
				{/if}
				{#if status === 'error'}
					<div
						class="flex items-center justify-center rounded-b-md border-t border-line bg-surface-sunken px-2 py-1"
					>
						<button
							type="button"
							class="inline-flex items-center gap-1 rounded px-2 py-0.5 text-xs/5 font-medium text-brand-text hover:text-brand-text-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus [@media(pointer:coarse)]:min-h-11 [@media(pointer:coarse)]:min-w-11"
							aria-label="Retry {label}"
							data-testid="attachment-image-retry"
							onclick={(event) => void retryImage(img.id, event.currentTarget)}
						>
							<RotateCw class="size-3" aria-hidden="true" />
							Retry
						</button>
					</div>
				{:else if status !== 'authless'}
					<button
						type="button"
						class="absolute inset-0 cursor-pointer rounded-md focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-focus"
						aria-label={showRefLabels ? `View ${refLabel}, ${label}` : `View ${label}`}
						data-testid="attachment-image-trigger"
						onclick={(event) => openLightbox(idx, event.currentTarget)}
					></button>
				{/if}
			</div>
		{/each}
	</div>
	<ImageLightbox
		bind:open={lightboxOpen}
		bind:index={lightboxIndex}
		{images}
		{organizationId}
		opener={lightboxOpener}
		fallback={lightboxFallbackFocus}
	/>
{/if}

{#if documents.length > 0}
	<ul
		class={compact ? 'mt-1.5 flex flex-wrap gap-2' : 'mt-2 flex flex-wrap gap-2.5'}
		aria-label="Attachments"
	>
		{#each documents as doc, idx (doc.id)}
			{@const refLabel = showRefLabels ? `File ${idx + 1}` : undefined}
			<DocumentAttachmentChip
				attachment={doc}
				{organizationId}
				{compact}
				{refLabel}
				highlighted={!!refLabel && activeRef === refLabel}
				{onRefHover}
			/>
		{/each}
	</ul>
{/if}

<style>
	.chat-att-tag {
		color: var(--tone-accent-ink);
		background: var(--tone-accent-bg);
	}
	.chat-att-tile.is-ref-hit {
		outline: 2px solid var(--tone-accent);
		outline-offset: 2px;
	}
</style>
