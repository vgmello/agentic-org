<!--
  @component
  Slim draggable + keyboard-accessible resize splitter on the left edge of an inline ThreadPanel (>= 1280px).
  1px quiet line + subtle two-bar grip, accent on hover/focus/drag, 24px hit area, WCAG 1.4.13 Escape tooltip.
-->
<script lang="ts">
	import { onDestroy } from 'svelte';
	import { THREAD_PANEL_MIN_WIDTH, THREAD_PANEL_STEP, clampPanelWidth } from '../../panel-width';

	let {
		width,
		maxWidth,
		label = 'Resize thread',
		onresize,
		oncommit
	}: {
		width: number;
		maxWidth: number;
		label?: string;
		onresize: (width: number) => void;
		oncommit: (width: number) => void;
	} = $props();

	const descId = 'chat-panel-resize-desc';
	let dragging = $state(false);
	let hovered = $state(false);
	let focused = $state(false);
	let tipDismissed = $state(false);
	let activeCleanup: (() => void) | undefined;
	const tipVisible = $derived((dragging || hovered || focused) && !tipDismissed);

	onDestroy(() => {
		activeCleanup?.();
		activeCleanup = undefined;
	});

	function handleKeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			if (tipVisible) {
				tipDismissed = true;
				event.stopPropagation();
			}
			return;
		}
		const target =
			event.key === 'ArrowLeft'
				? width + THREAD_PANEL_STEP
				: event.key === 'ArrowRight'
					? width - THREAD_PANEL_STEP
					: event.key === 'Home'
						? THREAD_PANEL_MIN_WIDTH
						: event.key === 'End'
							? maxWidth
							: undefined;
		if (target === undefined) return;
		event.preventDefault();
		const next = clampPanelWidth(target, maxWidth);
		onresize(next);
		oncommit(next);
	}

	function handlePointerDown(event: PointerEvent) {
		if (event.button !== 0) return;
		const sep = event.currentTarget as HTMLElement;
		const frame = sep.closest<HTMLElement>('.chat-frame');
		if (!frame) return;
		event.preventDefault();
		tipDismissed = false;
		dragging = true;
		try {
			sep.setPointerCapture?.(event.pointerId);
		} catch {
			/* Synthetic pointer events without an active pointer id skip capture. */
		}
		let lastWidth: number | undefined;

		const onMove = (moveEvent: PointerEvent) => {
			const right = frame.getBoundingClientRect().right;
			lastWidth = clampPanelWidth(right - moveEvent.clientX, maxWidth);
			onresize(lastWidth);
		};

		const finish = () => {
			sep.removeEventListener('pointermove', onMove);
			sep.removeEventListener('pointerup', finish);
			sep.removeEventListener('pointercancel', finish);
			activeCleanup = undefined;
			dragging = false;
			if (lastWidth !== undefined) oncommit(lastWidth);
		};

		activeCleanup?.();
		activeCleanup = finish;
		sep.addEventListener('pointermove', onMove);
		sep.addEventListener('pointerup', finish, { once: true });
		sep.addEventListener('pointercancel', finish, { once: true });
	}
</script>

<div
	role="slider"
	aria-orientation="vertical"
	aria-label={label}
	aria-describedby={descId}
	aria-valuemin={THREAD_PANEL_MIN_WIDTH}
	aria-valuemax={maxWidth}
	aria-valuenow={width}
	aria-valuetext="{width}px"
	tabindex="0"
	data-testid="thread-resize-handle"
	class="chat-panel-resize hidden min-[1280px]:block"
	class:is-resizing={dragging}
	onpointerdown={handlePointerDown}
	onpointerenter={() => {
		hovered = true;
		tipDismissed = false;
	}}
	onpointerleave={() => {
		hovered = false;
	}}
	onfocus={() => {
		focused = true;
		tipDismissed = false;
	}}
	onblur={() => {
		focused = false;
		tipDismissed = false;
	}}
	onkeydown={handleKeydown}
>
	<span id={descId} class="sr-only">Drag, or use the arrow keys</span>
	{#if tipVisible}
		<span class="chat-panel-resize-tip" role="tooltip">{label}</span>
	{/if}
</div>

<style>
	/* 24px hit area centered on the panel's left edge; the line and two-bar grip stay slim. */
	.chat-panel-resize {
		position: absolute;
		z-index: 20;
		top: 0;
		bottom: 0;
		left: -12px;
		width: 24px;
		cursor: col-resize;
		touch-action: none;
	}
	.chat-panel-resize::after {
		content: '';
		position: absolute;
		top: 0;
		bottom: 0;
		left: 11.5px;
		width: 1px;
		background: var(--exec-border-hi, var(--line-strong, var(--line)));
		transition: background-color 0.12s ease;
	}
	.chat-panel-resize::before {
		content: '';
		position: absolute;
		z-index: 1;
		top: 50%;
		left: 9px;
		width: 6px;
		height: 16px;
		margin-block-start: -8px;
		border-radius: 1px;
		background: linear-gradient(
			to right,
			var(--fg-subtle) 0 2px,
			transparent 2px 4px,
			var(--fg-subtle) 4px 6px
		);
		opacity: 0.8;
		transition:
			opacity 0.12s ease,
			height 0.12s ease,
			margin-block-start 0.12s ease;
	}
	.chat-panel-resize:hover::after,
	.chat-panel-resize:focus-visible::after,
	.chat-panel-resize.is-resizing::after {
		left: 11px;
		width: 2px;
		background: var(--tone-accent, var(--brand));
	}
	.chat-panel-resize:hover::before,
	.chat-panel-resize:focus-visible::before,
	.chat-panel-resize.is-resizing::before {
		opacity: 1;
		height: 20px;
		margin-block-start: -10px;
		background: linear-gradient(
			to right,
			var(--tone-accent, var(--brand)) 0 2px,
			transparent 2px 4px,
			var(--tone-accent, var(--brand)) 4px 6px
		);
	}
	.chat-panel-resize-tip {
		position: absolute;
		z-index: 30;
		top: 50%;
		right: calc(100% - 2px);
		transform: translateY(-50%);
		padding: 4px 8px;
		border-radius: 6px;
		white-space: nowrap;
		font-size: 0.75rem;
		line-height: 1.25rem;
		font-weight: 600;
		color: var(--popover-foreground, var(--fg));
		background: var(--popover, var(--surface-overlay));
		box-shadow:
			inset 0 0 0 1px var(--line-strong, var(--line)),
			0 4px 12px color-mix(in srgb, var(--fg) 18%, transparent);
		pointer-events: none;
	}
	.chat-panel-resize:focus-visible {
		outline: none;
	}
	@media (prefers-reduced-motion: reduce) {
		.chat-panel-resize::before,
		.chat-panel-resize::after,
		.chat-panel-resize-tip {
			transition: none;
		}
	}
</style>
