<!--
  @component
  Authenticated raster image attachment rendered exclusively via the bounded LRU blob: cache.
  Uses Svelte 5 {@attach} (zero $effect) to acquire/release cache refs and abort in-flight loads.
-->
<script module lang="ts">
	export type AttachmentImageStatus = 'loading' | 'ready' | 'authless' | 'error';
</script>

<script lang="ts">
	import { untrack } from 'svelte';
	import ImageOff from '@lucide/svelte/icons/image-off';
	import RotateCw from '@lucide/svelte/icons/rotate-cw';
	import { attachmentBlobCache } from '$lib/platform/http/attachment-blob-cache';
	import { hasAttachmentSessionPair, type AttachmentMeta } from '$lib/platform/http/attachments';
	import { toAppError } from '$lib/proto';
	import { cn } from '$lib/utils.js';
	import { useAttachmentOrgId } from './context';

	let {
		attachment,
		organizationId,
		class: className,
		imgClass,
		alt,
		retryable = true,
		lazy = false,
		revalidate = false,
		retryToken = 0,
		onStatusChange
	}: {
		attachment: AttachmentMeta;
		organizationId?: string;
		class?: string;
		imgClass?: string;
		alt?: string;
		/** Render an inline Retry button on load error. Set false when wrapped inside an outer button. */
		retryable?: boolean;
		lazy?: boolean;
		revalidate?: boolean;
		/** External retry counter (incremented by parent sibling controls when retryable is false). */
		retryToken?: number;
		onStatusChange?: (status: AttachmentImageStatus) => void;
	} = $props();

	const getAmbientOrgId = useAttachmentOrgId();
	const orgId = $derived(organizationId ?? getAmbientOrgId?.() ?? '');
	const altText = $derived(alt ?? (attachment.title || attachment.filename));
	const aspectStyle = $derived(
		attachment.width && attachment.height
			? `aspect-ratio: ${attachment.width} / ${attachment.height};`
			: undefined
	);

	type LoadState =
		| { kind: 'loading'; key: string }
		| { kind: 'ready'; key: string; url: string }
		| { kind: 'authless'; key: string; message: string }
		| { kind: 'error'; key: string; message: string };

	let loadState = $state.raw<LoadState>({ kind: 'loading', key: '' });
	let retryCount = $state(0);
	const attachmentId = $derived(attachment.id);
	const loadAttempt = $derived(retryCount + retryToken);

	function setLoadState(next: LoadState) {
		loadState = next;
		untrack(() => onStatusChange?.(next.kind));
	}

	function loadAttachmentBlob(targetOrgId: string, targetId: string, revalidate: boolean) {
		return () => {
			const key = `${targetOrgId}:${targetId}`;
			if (!targetOrgId || !targetId) {
				setLoadState({ kind: 'error', key, message: 'Image unavailable.' });
				return;
			}
			if (!hasAttachmentSessionPair()) {
				setLoadState({
					kind: 'authless',
					key,
					message: 'Sign in with a browser session to view images.'
				});
				return;
			}
			const controller = new AbortController();
			let acquiredKey: string | undefined;
			let acquiredUrl: string | undefined;
			let active = true;
			let invalidated = false;
			setLoadState({ kind: 'loading', key });
			const unsubscribe = attachmentBlobCache.subscribeInvalidation(key, (error) => {
				invalidated = true;
				setLoadState({
					kind: 'error',
					key,
					message: toAppError(error).message || 'Image unavailable.'
				});
			});

			const options = { signal: controller.signal, revalidate };
			void attachmentBlobCache.acquire(targetOrgId, targetId, options).then(
				(handle) => {
					if (!active || invalidated) {
						attachmentBlobCache.release(handle.key, handle.objectUrl);
						return;
					}
					acquiredKey = handle.key;
					acquiredUrl = handle.objectUrl;
					setLoadState({ kind: 'ready', key, url: handle.objectUrl });
				},
				(err: unknown) => {
					if (!active || invalidated || controller.signal.aborted) return;
					const appErr = toAppError(err);
					if (appErr.code === 'not_authorized' && !hasAttachmentSessionPair()) {
						setLoadState({ kind: 'authless', key, message: appErr.message });
						return;
					}
					setLoadState({
						kind: 'error',
						key,
						message: appErr.message || 'Could not load image.'
					});
				}
			);

			return () => {
				active = false;
				unsubscribe();
				controller.abort();
				if (acquiredKey) {
					attachmentBlobCache.release(acquiredKey, acquiredUrl);
				}
			};
		};
	}

	// `_attempt` is read only by the `$derived` call below: a new retry attempt yields a new
	// attachment function, so `{@attach}` tears down the old load and starts a fresh one.
	function watchBlob(
		targetOrg: string,
		targetId: string,
		_attempt: number,
		observeVisibility: boolean,
		revalidate: boolean
	) {
		const load = loadAttachmentBlob(targetOrg, targetId, revalidate);
		return (node: HTMLElement) => {
			if (!observeVisibility || typeof IntersectionObserver === 'undefined') return load();
			let visible = false;
			let active = true;
			let release: ReturnType<typeof load>;
			const reset = () => setLoadState({ kind: 'loading', key: `${targetOrg}:${targetId}` });
			reset();
			const observer = new IntersectionObserver(
				([entry]) => {
					if (!active || !entry || entry.isIntersecting === visible) return;
					visible = entry.isIntersecting;
					if (visible) release = load();
					else {
						reset();
						release?.();
						release = undefined;
					}
				},
				{ rootMargin: '128px' }
			);
			observer.observe(node);
			return () => {
				active = false;
				observer.disconnect();
				release?.();
			};
		};
	}

	const blobAttachment = $derived(watchBlob(orgId, attachmentId, loadAttempt, lazy, revalidate));
</script>

<div
	{@attach blobAttachment}
	class={cn('relative overflow-hidden rounded-md bg-surface-raised', className)}
	style={!lazy && loadState.kind === 'loading' ? aspectStyle : undefined}
	data-testid="attachment-image"
	data-attachment-id={attachmentId}
	data-status={loadState.kind}
>
	{#if loadState.kind === 'ready'}
		<img
			src={loadState.url}
			alt={altText}
			width={attachment.width}
			height={attachment.height}
			loading="lazy"
			decoding="async"
			class={cn('block max-w-full object-contain', imgClass)}
		/>
	{:else if loadState.kind === 'loading'}
		<div
			class="flex h-full min-h-24 w-full items-center justify-center bg-surface-overlay animate-pulse motion-reduce:animate-none"
			role="status"
			aria-label="Loading {altText}"
		>
			<span class="sr-only">Loading {altText}…</span>
		</div>
	{:else if loadState.kind === 'authless'}
		<div
			class="flex min-h-20 flex-col items-center justify-center gap-1 px-3 py-3 text-center text-xs/5 text-fg-muted {retryable
				? 'border border-line'
				: ''}"
			data-testid="attachment-image-authless"
		>
			<ImageOff class="size-4 text-fg-subtle" aria-hidden="true" />
			<span class="font-medium text-fg-body">{altText}</span>
			<span>{loadState.message}</span>
		</div>
	{:else}
		<div
			class="flex min-h-20 flex-col items-center justify-center gap-1.5 px-3 py-3 text-center text-xs/5 text-fg-muted {retryable
				? 'border border-line'
				: ''}"
			data-testid="attachment-image-error"
		>
			<ImageOff class="size-4 text-danger" aria-hidden="true" />
			<span>{loadState.message}</span>
			{#if retryable}
				<button
					type="button"
					class="inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium text-brand-text hover:text-brand-text-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus [@media(pointer:coarse)]:min-h-11"
					aria-label="Retry {altText}"
					onclick={() => (retryCount += 1)}
				>
					<RotateCw class="size-3" aria-hidden="true" />
					Retry
				</button>
			{/if}
		</div>
	{/if}
</div>
