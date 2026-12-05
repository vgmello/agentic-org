export interface EarlierAsksState {
	count: number;
	nearestId?: string;
	nearestTitle?: string;
}

export const BOUNDARY_GAP = 8;
const SLIVER_PX = 56;
const SPACER_CAP_PX = 120;
const DOCUMENT_POSITION_FOLLOWING = 4;

const yOf = (listEl: HTMLElement, el: HTMLElement): number =>
	el.getBoundingClientRect().top - listEl.getBoundingClientRect().top + listEl.scrollTop;

export function spacerOf(listEl: HTMLElement): number {
	return Number(listEl.dataset?.spacer) || 0;
}

export function setSpacer(listEl: HTMLElement, px: number): void {
	const clamped = Math.max(0, Math.round(px));
	if (listEl.dataset) listEl.dataset.spacer = String(clamped);
	listEl.style?.setProperty('--chat-spacer', `${clamped}px`);
}

function scrollToY(listEl: HTMLElement, y: number): void {
	const naturalMax = Math.max(0, listEl.scrollHeight - spacerOf(listEl) - listEl.clientHeight);
	setSpacer(listEl, Math.max(0, y - naturalMax));
	listEl.scrollTop = Math.max(0, Math.round(y));
}

/** Height of an older-day sticky divider (0 if none exists). */
export function olderBandOf(listEl: HTMLElement): number {
	return listEl.querySelector<HTMLElement>('.chat-day:not(.is-today)')?.offsetHeight || 0;
}

/** Height of the currently pinned older-day divider (always 0 while reading Today). */
export function activeBandOf(listEl: HTMLElement): number {
	return listEl.querySelector<HTMLElement>('.chat-day.is-stuck')?.offsetHeight || 0;
}

/**
 * Returns the sticky day-band height that applies to `el`:
 * `0` when `el` sits in Today (after `.chat-day.is-today`, which renders no pinned label),
 * otherwise the older-day divider height.
 */
export function bandFor(listEl: HTMLElement, el: HTMLElement | null): number {
	const today = listEl.querySelector<HTMLElement>('.chat-day.is-today');
	if (
		today &&
		el &&
		typeof today.compareDocumentPosition === 'function' &&
		(today.compareDocumentPosition(el) & DOCUMENT_POSITION_FOLLOWING) !== 0
	) {
		return 0;
	}
	return olderBandOf(listEl);
}

/** Visible top edge of the stream beneath any currently pinned older-day band. */
export function streamViewTop(listEl: HTMLElement): number {
	return listEl.getBoundingClientRect().top + activeBandOf(listEl);
}

/**
 * Syncs sticky older-day headers (`.chat-day:not(.is-today)`):
 * - `.is-stuck` adds a solid stream-canvas band when pinned at the top of `listEl`.
 * - `.is-past` hides older pinned headers once the unlabelled Today divider reaches the top.
 * - Updates `--chat-band` to the visible pinned band height (`0px` on Today).
 */
export function syncStuckDayHeaders(listEl: HTMLElement): void {
	const top = listEl.getBoundingClientRect().top;
	const today = listEl.querySelector<HTMLElement>('.chat-day.is-today');
	const inToday = today !== null && today.getBoundingClientRect().top - top < 1;
	const older = [...listEl.querySelectorAll<HTMLElement>('.chat-day:not(.is-today)')];
	let stuckIdx = -1;
	if (listEl.scrollTop > 0 && !inToday) {
		for (let i = 0; i < older.length; i += 1) {
			if (older[i].getBoundingClientRect().top - top < 1) stuckIdx = i;
		}
	}
	for (let i = 0; i < older.length; i += 1) {
		older[i].classList.toggle('is-stuck', i === stuckIdx);
		older[i].classList.toggle('is-past', inToday || (stuckIdx >= 0 && i < stuckIdx));
	}
	const band = stuckIdx >= 0 ? older[stuckIdx].offsetHeight || 0 : 0;
	listEl.style?.setProperty('--chat-band', `${band}px`);
}

/**
 * Marks the single message cut by the stream's visible top edge with `.is-cut` so its author
 * header sticks flush at the stream top (or flush beneath an older-day band, zero gap on Today).
 * Skips sticking when the scrollport is too short (e.g. heavy text zoom) to leave readable room
 * beneath the pinned header.
 */
export function syncCutMessageHeader(listEl: HTMLElement): HTMLElement | null {
	const band = activeBandOf(listEl);
	listEl.style?.setProperty('--chat-band', `${band}px`);
	for (const prev of listEl.querySelectorAll<HTMLElement>('[data-testid="message"].is-cut')) {
		prev.classList.remove('is-cut');
	}
	const top = listEl.getBoundingClientRect().top + band;
	const availableHeight = listEl.clientHeight > 0 ? listEl.clientHeight - band : 0;
	const messages = [...listEl.querySelectorAll<HTMLElement>('[data-testid="message"]')];
	const cut =
		messages.find((m) => {
			const r = m.getBoundingClientRect();
			const hd = m.querySelector?.<HTMLElement>('[data-msg-hd]')?.offsetHeight || 0;
			if (availableHeight > 0 && availableHeight < Math.max(200, hd * 3)) return false;
			return r.top < top - 1 && r.bottom > top + Math.max(32, hd + 24);
		}) ?? null;
	cut?.classList.add('is-cut');
	return cut;
}

/** Releases `.is-cut` immediately on scroll when the cut message's top returns into view. */
export function releaseCutMessageHeader(listEl: HTMLElement): void {
	const cut = listEl.querySelector<HTMLElement>('[data-testid="message"].is-cut');
	if (cut && cut.getBoundingClientRect().top >= streamViewTop(listEl) - 1) {
		cut.classList.remove('is-cut');
	}
}

/**
 * If an opening position leaves only a thin attachment sliver (<= 56px) under the sticky header,
 * advances just past that message within the boundary spacer cap so no thumbnail reads as a strip.
 */
export function clearSliver(listEl: HTMLElement): boolean {
	const cut = listEl.querySelector?.<HTMLElement>('[data-testid="message"].is-cut') ?? null;
	const atts =
		cut?.querySelector?.<HTMLElement>(
			'[aria-label="Attachments"], [data-testid="attachment-gallery"]'
		) ?? null;
	if (!cut || !atts) return false;
	const top = streamViewTop(listEl);
	const hd = cut.querySelector?.<HTMLElement>('[data-msg-hd]')?.offsetHeight || 0;
	const r = atts.getBoundingClientRect();
	const shown = r.bottom - top - hd;
	if (r.top >= top + hd || shown <= 0 || shown > SLIVER_PX) return false;
	const past = cut.getBoundingClientRect().bottom - top + BOUNDARY_GAP;
	if (past > Math.min(SPACER_CAP_PX, listEl.clientHeight / 5) + SLIVER_PX) return false;
	scrollToY(listEl, listEl.scrollTop + past);
	syncStuckDayHeaders(listEl);
	syncCutMessageHeader(listEl);
	return true;
}

const OPEN_ASK_SELECTOR = '[data-testid="ask-card"][data-answered="false"]';

function findCutAskMessage(listEl: HTMLElement): HTMLElement | null {
	const top = streamViewTop(listEl);
	const messages = [...listEl.querySelectorAll<HTMLElement>('[data-testid="message"]')];
	return (
		messages.find((m) => {
			const card = m.querySelector?.<HTMLElement>(OPEN_ASK_SELECTOR) ?? null;
			if (!card) return false;
			const prompt = card.querySelector?.<HTMLElement>('[data-ask-prompt]') ?? card;
			const hd = m.querySelector?.<HTMLElement>('[data-msg-hd]')?.offsetHeight || 0;
			return (
				prompt.getBoundingClientRect().top < top + hd && card.getBoundingClientRect().bottom > top
			);
		}) ?? null
	);
}

/**
 * Ensures an open ask card is never cut off at the top edge on conversation open:
 * skips past an older cut ask when <= 40% blank space would follow, otherwise snaps to its start.
 */
export function snapToAsk(listEl: HTMLElement): boolean {
	const msg = findCutAskMessage(listEl);
	if (!msg) return false;
	const messages = [...listEl.querySelectorAll<HTMLElement>('[data-testid="message"]')];
	const openAskMessages = messages.filter((m) => m.querySelector?.(OPEN_ASK_SELECTOR));
	const newest = openAskMessages[openAskMessages.length - 1];
	const past = msg.getBoundingClientRect().bottom - streamViewTop(listEl) + BOUNDARY_GAP;
	const remaining = listEl.scrollHeight - spacerOf(listEl) - listEl.clientHeight - listEl.scrollTop;
	const blank = past - remaining;
	if (msg !== newest && blank <= listEl.clientHeight * 0.4) {
		scrollToY(listEl, listEl.scrollTop + past);
	} else {
		scrollToY(listEl, Math.max(0, yOf(listEl, msg) - BOUNDARY_GAP - bandFor(listEl, msg)));
	}
	syncStuckDayHeaders(listEl);
	syncCutMessageHeader(listEl);
	return true;
}

function askTitleOf(card: HTMLElement): string {
	const prompt = card.querySelector<HTMLElement>('[data-ask-prompt]');
	const raw = (prompt?.textContent ?? card.textContent ?? '').trim();
	const firstLine = raw
		.split('\n')
		.map((line) => line.trim())
		.find((line) => line.length > 0);
	return firstLine ?? '';
}

function openAsksAboveFold(listEl: HTMLElement): HTMLElement[] {
	const top = listEl.getBoundingClientRect().top;
	return [...listEl.querySelectorAll<HTMLElement>(OPEN_ASK_SELECTOR)].filter(
		(card) => card.getBoundingClientRect().bottom < top + BOUNDARY_GAP
	);
}

/** Computes open ask cards scrolled above the top edge of `listEl`, naming the nearest one. */
export function computeEarlierAsksAbove(listEl: HTMLElement): EarlierAsksState {
	const cards = openAsksAboveFold(listEl);
	if (cards.length === 0) return { count: 0 };
	const nearest = cards[cards.length - 1];
	const nearestId = nearest.dataset?.askId || undefined;
	const nearestTitle = askTitleOf(nearest) || undefined;
	return { count: cards.length, nearestId, nearestTitle };
}

/**
 * Jumps to the nearest earlier open ask above the fold, positioning its message cleanly below
 * any applicable sticky day header and moving temporary focus to the ask prompt.
 */
export function jumpToEarlierAsk(listEl: HTMLElement | undefined): boolean {
	if (!listEl) return false;
	const cards = openAsksAboveFold(listEl);
	const card = cards[cards.length - 1];
	if (!card) return false;
	const msg = card.closest<HTMLElement>('[data-testid="message"]') ?? card;
	const targetDelta =
		msg.getBoundingClientRect().top -
		listEl.getBoundingClientRect().top -
		BOUNDARY_GAP -
		bandFor(listEl, msg);
	listEl.scrollTop = Math.max(0, Math.round(listEl.scrollTop + targetDelta));
	syncStuckDayHeaders(listEl);
	syncCutMessageHeader(listEl);
	const focusTarget = card.querySelector<HTMLElement>('[data-ask-prompt]') ?? card;
	const temporary = focusTarget.tabIndex < 0 && !focusTarget.hasAttribute('tabindex');
	if (temporary) focusTarget.tabIndex = -1;
	focusTarget.focus({ preventScroll: true });
	if (temporary) {
		const clear = () => {
			if (focusTarget.getAttribute('tabindex') === '-1') focusTarget.removeAttribute('tabindex');
		};
		if (document.activeElement === focusTarget) {
			focusTarget.addEventListener('blur', clear, { once: true });
		} else {
			clear();
		}
	}
	return true;
}
