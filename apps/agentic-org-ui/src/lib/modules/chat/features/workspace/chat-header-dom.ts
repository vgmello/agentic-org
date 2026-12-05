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
