<!--
  @component
  Clickable document attachment card (PDF, DOCX, XLSX, MD, TXT, CSV, JSON, archives) with a large
  type-coded icon, filename, extension badge, size/pages/status metadata, and authenticated download
  via the session-bound binary transport.
-->
<script lang="ts">
	import Download from '@lucide/svelte/icons/download';
	import File from '@lucide/svelte/icons/file';
	import FileArchive from '@lucide/svelte/icons/file-archive';
	import FileBraces from '@lucide/svelte/icons/file-braces';
	import FileSpreadsheet from '@lucide/svelte/icons/file-spreadsheet';
	import FileText from '@lucide/svelte/icons/file-text';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import type { AttachmentMeta } from '$lib/platform/http/attachments';
	import { toAppError } from '$lib/proto';
	import { useAttachmentOrgId } from './context';
	import {
		artifactStatusLabel,
		fileCardAppearance,
		formatBytes,
		mimeBadgeLabel,
		triggerAttachmentDownload,
		type FileCardTone
	} from './model';

	let {
		attachment,
		organizationId,
		compact = false,
		refLabel,
		highlighted = false,
		onRefHover
	}: {
		attachment: AttachmentMeta;
		organizationId?: string;
		compact?: boolean;
		refLabel?: string;
		highlighted?: boolean;
		onRefHover?: (label: string | null) => void;
	} = $props();

	const TONE_CLASSES: Record<FileCardTone, string> = {
		positive: 'bg-positive/15 text-positive-text',
		danger: 'bg-danger/15 text-danger-text',
		brand: 'bg-brand/15 text-brand-text',
		warning: 'bg-warning/15 text-warning-text',
		neutral: 'bg-surface-overlay text-fg-secondary'
	};

	const getAmbientOrgId = useAttachmentOrgId();
	const orgId = $derived(organizationId ?? getAmbientOrgId?.() ?? '');
	const label = $derived(attachment.title || attachment.filename);
	const mimeLabel = $derived(mimeBadgeLabel(attachment.mime_type, attachment.filename));
	const appearance = $derived(fileCardAppearance(attachment.mime_type, attachment.filename));
	const iconTone = $derived(TONE_CLASSES[appearance.tone]);
	const sizeLabel = $derived(formatBytes(attachment.byte_count));
	const pagesLabel = $derived(
		attachment.page_count && attachment.page_count > 0 ? `${attachment.page_count} pp.` : undefined
	);
	const sizeSummary = $derived(pagesLabel ? `${sizeLabel} · ${pagesLabel}` : sizeLabel);
	const statusBadge = $derived(
		attachment.artifact_status !== 'final'
			? artifactStatusLabel(attachment.artifact_status)
			: undefined
	);

	let downloading = $state(false);
	let downloadError = $state<string | undefined>();

	async function handleDownload() {
		if (!orgId || downloading) return;
		downloading = true;
		downloadError = undefined;
		try {
			await triggerAttachmentDownload(orgId, attachment.id, attachment.filename);
		} catch (err) {
			downloadError = toAppError(err).message;
		} finally {
			downloading = false;
		}
	}
</script>

{#snippet fileIcon(sizeClass: string)}
	{#if appearance.icon === 'spreadsheet'}
		<FileSpreadsheet class={sizeClass} aria-hidden="true" />
	{:else if appearance.icon === 'document'}
		<FileText class={sizeClass} aria-hidden="true" />
	{:else if appearance.icon === 'code'}
		<FileBraces class={sizeClass} aria-hidden="true" />
	{:else if appearance.icon === 'archive'}
		<FileArchive class={sizeClass} aria-hidden="true" />
	{:else}
		<File class={sizeClass} aria-hidden="true" />
	{/if}
{/snippet}

<li
	class={compact
		? 'flex max-w-full flex-col gap-1'
		: 'flex w-full max-w-[min(13.5rem,100%)] flex-col gap-1 sm:w-[min(13rem,100%)]'}
	data-testid="document-attachment-chip"
	data-attachment-id={attachment.id}
	data-ref={refLabel}
	onpointerenter={() => refLabel && onRefHover?.(refLabel)}
	onpointerleave={() => refLabel && onRefHover?.(null)}
	onfocusin={() => refLabel && onRefHover?.(refLabel)}
	onfocusout={(event) => {
		if (
			refLabel &&
			!(event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget))
		) {
			onRefHover?.(null);
		}
	}}
>
	{#if compact}
		<button
			type="button"
			class="chat-doc-btn group flex min-h-14 w-full max-w-full cursor-pointer items-center gap-3 rounded-lg border border-line bg-surface-raised px-3 py-2 text-left transition-colors hover:border-line-strong hover:bg-surface-overlay focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-focus disabled:cursor-not-allowed disabled:opacity-50 aria-disabled:cursor-wait aria-disabled:opacity-70 motion-reduce:transition-none sm:max-w-[min(20rem,100%)] sm:min-w-[min(15rem,100%)] {highlighted
				? 'is-ref-hit'
				: ''}"
			disabled={!orgId}
			aria-disabled={downloading || undefined}
			aria-busy={downloading || undefined}
			onclick={() => void handleDownload()}
			data-testid="download-attachment"
		>
			<span class="sr-only">{refLabel ? `Download ${refLabel},` : 'Download'}</span>
			<span
				class="inline-flex size-9 shrink-0 items-center justify-center rounded-md ring-1 ring-inset ring-line-subtle {iconTone}"
				aria-hidden="true"
			>
				{@render fileIcon('size-5')}
			</span>
			<span class="flex min-w-0 flex-1 flex-col gap-0.5">
				<span class="flex min-w-0 items-center gap-1.5">
					{#if refLabel}
						<span
							class="chat-att-tag shrink-0 rounded px-1.5 text-[11px]/4 font-semibold whitespace-nowrap"
							data-testid="attachment-ref-tag">{refLabel}</span
						>
					{/if}
					<span
						class="truncate text-xs/5 font-semibold text-fg group-hover:text-brand-text-strong"
						title={label}>{label}</span
					>
				</span>
				<span class="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-[11px]/4 text-fg-muted">
					<span class="shrink-0 font-mono font-medium text-fg-secondary">{mimeLabel}</span>
					<span class="shrink-0">{sizeSummary}</span>
					{#if statusBadge}
						<span
							class="shrink-0 rounded bg-surface-chip px-1 font-medium text-fg-secondary"
							data-testid="artifact-status"
						>
							{statusBadge}
						</span>
					{/if}
				</span>
			</span>
			<span
				class="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-fg-muted transition-colors group-hover:bg-brand/15 group-hover:text-brand-text motion-reduce:transition-none"
				aria-hidden="true"
			>
				{#if downloading}
					<LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" />
				{:else}
					<Download class="size-4" />
				{/if}
			</span>
		</button>
	{:else}
		<button
			type="button"
			class="chat-doc-btn group flex min-h-32 w-full flex-1 cursor-pointer flex-col justify-between gap-3 rounded-xl border border-line bg-surface-raised p-3.5 text-left shadow-xs transition-colors hover:border-line-strong hover:bg-surface-overlay focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-focus disabled:cursor-not-allowed disabled:opacity-50 aria-disabled:cursor-wait aria-disabled:opacity-70 motion-reduce:transition-none {highlighted
				? 'is-ref-hit'
				: ''}"
			disabled={!orgId}
			aria-disabled={downloading || undefined}
			aria-busy={downloading || undefined}
			onclick={() => void handleDownload()}
			data-testid="download-attachment"
		>
			<span class="sr-only">{refLabel ? `Download ${refLabel},` : 'Download'}</span>
			<span class="flex w-full items-start justify-between gap-2">
				<span
					class="inline-flex size-11 shrink-0 items-center justify-center rounded-lg ring-1 ring-inset ring-line-subtle {iconTone}"
					aria-hidden="true"
				>
					{@render fileIcon('size-6')}
				</span>
				<span
					class="inline-flex size-8 shrink-0 items-center justify-center rounded-lg bg-surface-overlay/70 text-fg-muted transition-colors group-hover:bg-brand/15 group-hover:text-brand-text motion-reduce:transition-none"
					aria-hidden="true"
				>
					{#if downloading}
						<LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" />
					{:else}
						<Download class="size-4" />
					{/if}
				</span>
			</span>
			<span class="flex min-w-0 flex-col gap-1.5">
				{#if refLabel}
					<span
						class="chat-att-tag w-fit rounded px-1.5 text-[11px]/4 font-semibold whitespace-nowrap"
						data-testid="attachment-ref-tag">{refLabel}</span
					>
				{/if}
				<span
					class="line-clamp-2 text-sm/5 font-semibold text-fg [overflow-wrap:anywhere] group-hover:text-brand-text-strong"
					title={label}>{label}</span
				>
				<span class="flex flex-wrap items-center gap-x-1.5 gap-y-1 text-xs/4 text-fg-muted">
					<span
						class="shrink-0 rounded bg-surface-overlay px-1.5 py-0.5 font-mono text-[11px]/4 font-medium text-fg-secondary"
					>
						{mimeLabel}
					</span>
					<span class="shrink-0">{sizeSummary}</span>
					{#if statusBadge}
						<span
							class="shrink-0 rounded bg-surface-chip px-1.5 py-0.5 text-[11px]/4 font-medium text-fg-secondary"
							data-testid="artifact-status"
						>
							{statusBadge}
						</span>
					{/if}
				</span>
			</span>
		</button>
	{/if}
	{#if downloadError}
		<small class="px-1 text-xs/4 text-danger" role="alert">{downloadError}</small>
	{/if}
</li>

<style>
	.chat-att-tag {
		color: var(--tone-accent-ink);
		background: var(--tone-accent-soft);
	}
	.chat-doc-btn.is-ref-hit {
		outline: 2px solid var(--tone-accent);
		outline-offset: 2px;
	}
</style>
