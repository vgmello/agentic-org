import { isEditableTarget } from '$lib/platform/workspace/shortcuts';

const MODAL_OVERLAY_SELECTOR =
	'[role="dialog"]:not(.work-reading), [role="menu"], [role="alertdialog"], [role="listbox"]';

/**
 * Observes a Chat header element and reports when `.chat-desc` wraps below `h2` or exceeds 2 lines,
 * matching the v6 prototype `placeDescription` behavior. Cleans up rAF and ResizeObserver on teardown.
 */
export function createTitleWrapAttachment(
	onChange: (below: boolean) => void,
	getLayoutKey?: () => string
) {
	return (headerEl: HTMLElement) => {
		if (getLayoutKey && getLayoutKey() === '') {
			headerEl.classList.remove('is-desc-below');
			onChange(false);
			return;
		}
		let frame = 0;
		const measure = () => {
			frame = 0;
			if (!headerEl.isConnected) return;
			const titleEl = headerEl.querySelector<HTMLElement>('.chat-titleline > h2');
			const descEl = headerEl.querySelector<HTMLElement>('.chat-titleline > .chat-desc');
			if (!titleEl || !descEl || descEl.offsetParent === null) {
				headerEl.classList.remove('is-desc-below');
				onChange(false);
				return;
			}
			headerEl.classList.remove('is-desc-below');
			const lh = parseFloat(getComputedStyle(descEl).lineHeight) || 20;
			const wrappedBelow = descEl.offsetTop >= titleEl.offsetTop + titleEl.offsetHeight - 2;
			const tallerThanTwoLines = descEl.offsetHeight > 2 * lh + 2;
			const next = wrappedBelow || tallerThanTwoLines;
			headerEl.classList.toggle('is-desc-below', next);
			onChange(next);
		};
		const schedule = () => {
			if (frame) cancelAnimationFrame(frame);
			frame = requestAnimationFrame(measure);
		};
		const ro = new ResizeObserver(() => {
			if (!headerEl.isConnected) {
				ro.disconnect();
				return;
			}
			schedule();
		});
		ro.observe(headerEl);
		schedule();
		return () => {
			if (frame) cancelAnimationFrame(frame);
			ro.disconnect();
		};
	};
}

/** Attaches a capture-phase `/` keyboard shortcut to open and focus in-conversation search. */
export function createSlashSearchAttachment(opts: {
	isEnabled: () => boolean;
	onOpen: () => void;
}) {
	return (headerEl: HTMLElement) => {
		const onKeydown = (event: KeyboardEvent) => {
			if (
				event.defaultPrevented ||
				event.isComposing ||
				event.keyCode === 229 ||
				event.key !== '/' ||
				event.metaKey ||
				event.ctrlKey ||
				event.altKey ||
				event.shiftKey ||
				event.repeat ||
				!opts.isEnabled()
			)
				return;
			if (
				document.querySelector(MODAL_OVERLAY_SELECTOR) ||
				isEditableTarget(event.target) ||
				headerEl.closest('[inert]')
			)
				return;
			event.preventDefault();
			event.stopPropagation();
			opts.onOpen();
		};
		window.addEventListener('keydown', onKeydown, { capture: true });
		return () => window.removeEventListener('keydown', onKeydown, { capture: true });
	};
}
