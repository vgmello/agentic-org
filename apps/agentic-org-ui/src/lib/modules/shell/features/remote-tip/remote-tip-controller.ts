import { isNonTabbableFocusTarget, type RemoteTipTrigger } from './remote-tip-bootstrap';

export const REMOTE_TIP_ID = 'remote-member-tip';
export const REMOTE_TIP_DELAY_MS = 120;

export interface RemoteTipControllerHost {
	readonly tipElement: HTMLElement | null;
	onShow: (anchor: HTMLElement, memberId: string) => void;
	onHide: () => void;
}

function matchesFocusVisible(el: Element): boolean {
	try {
		return el.matches(':focus-visible');
	} catch {
		return false;
	}
}

function matchesHover(el: Element): boolean {
	try {
		return el.matches(':hover');
	} catch {
		return false;
	}
}

export function clearRemoteTipAria(anchor: HTMLElement | null): void {
	if (anchor && anchor.getAttribute('aria-describedby') === REMOTE_TIP_ID) {
		anchor.removeAttribute('aria-describedby');
	}
}

export function setRemoteTipAria(anchor: HTMLElement | null): void {
	if (anchor) anchor.setAttribute('aria-describedby', REMOTE_TIP_ID);
}

/**
 * Delegated hover + keyboard-focus controller for `[data-remote-tip]` triggers,
 * matching v6 prototype `remote-tip.js` (`60ea3be4b`): 120ms hover intent/leave delay,
 * keyboard `focusin`/`focusout` (ignoring programmatic `tabindex="-1"` targets),
 * `Escape` dismiss (stopping propagation only while the tooltip is visibly mounted),
 * and scroll/route hide.
 */
export class RemoteTipController {
	activeAnchor: HTMLElement | null = null;
	activeMemberId: string | null = null;
	hadKeyboard = false;
	#showTimer: ReturnType<typeof setTimeout> | undefined;
	#hideTimer: ReturnType<typeof setTimeout> | undefined;
	#detach: (() => void) | undefined;

	constructor(private readonly host: RemoteTipControllerHost) {}

	clearTimers(): void {
		clearTimeout(this.#showTimer);
		clearTimeout(this.#hideTimer);
		this.#showTimer = undefined;
		this.#hideTimer = undefined;
	}

	show(anchor: HTMLElement, memberId: string): void {
		this.clearTimers();
		if (this.activeAnchor && this.activeAnchor !== anchor) {
			clearRemoteTipAria(this.activeAnchor);
		}
		this.activeAnchor = anchor;
		this.activeMemberId = memberId;
		this.host.onShow(anchor, memberId);
	}

	hide(): void {
		this.clearTimers();
		clearRemoteTipAria(this.activeAnchor);
		this.activeAnchor = null;
		this.activeMemberId = null;
		this.host.onHide();
	}

	scheduleHide(): void {
		this.clearTimers();
		this.#hideTimer = setTimeout(() => this.hide(), REMOTE_TIP_DELAY_MS);
	}

	noteRouteChange(): void {
		this.hadKeyboard = false;
		if (this.activeAnchor) this.hide();
		else this.clearTimers();
	}

	attach(initialTrigger?: RemoteTipTrigger | null): () => void {
		if (typeof document === 'undefined' || typeof window === 'undefined') return () => {};

		const onPointerover = (e: Event) => {
			if ((e as PointerEvent).pointerType === 'touch') return;
			const target = e.target as Element | null;
			const trig = target?.closest?.<HTMLElement>('[data-remote-tip]');
			if (!trig) return;
			const id = trig.dataset?.remoteTip;
			if (!id) return;
			this.clearTimers();
			if (this.activeAnchor === trig && this.activeMemberId === id) return;
			this.#showTimer = setTimeout(() => this.show(trig, id), REMOTE_TIP_DELAY_MS);
		};

		const onPointerout = (e: Event) => {
			const pe = e as PointerEvent;
			const target = (pe.target as Node | null) ?? null;
			const related = (pe.relatedTarget as Node | null) ?? null;
			const trig = (target as Element | null)?.closest?.<HTMLElement>('[data-remote-tip]') ?? null;
			if (trig && related && trig.contains(related)) return;
			if (related && this.host.tipElement?.contains(related)) return;
			if (trig) clearTimeout(this.#showTimer);
			if (!this.activeAnchor) return;
			if (!this.activeAnchor.isConnected) {
				this.hide();
				return;
			}
			const leftActive =
				trig === this.activeAnchor || (target !== null && this.activeAnchor.contains(target));
			if (leftActive && !(related && this.activeAnchor.contains(related))) {
				this.scheduleHide();
			}
		};

		const onFocusin = (e: Event) => {
			const target = e.target as Element | null;
			if (!target || (!this.hadKeyboard && !matchesFocusVisible(target))) return;
			const trig = target.closest?.<HTMLElement>('[data-remote-tip]');
			const id = trig?.dataset?.remoteTip;
			if (!trig || !id || isNonTabbableFocusTarget(target)) return;
			this.show(trig, id);
		};

		const onFocusout = (e: Event) => {
			if (!this.activeAnchor) return;
			const fe = e as FocusEvent;
			const related = (fe.relatedTarget as Node | null) ?? null;
			if (
				this.activeAnchor.isConnected &&
				related &&
				(this.activeAnchor.contains(related) || this.host.tipElement?.contains(related))
			) {
				return;
			}
			const target = (fe.target as Node | null) ?? null;
			if (
				!this.activeAnchor.isConnected ||
				(target !== null && this.activeAnchor.contains(target)) ||
				Boolean((target as Element | null)?.closest?.('[data-remote-tip]'))
			) {
				this.hide();
			}
		};

		const onPointerdown = () => {
			this.hadKeyboard = false;
			if (this.activeAnchor) this.hide();
			else this.clearTimers();
		};

		const onKeydownCapture = (e: Event) => {
			const ke = e as KeyboardEvent;
			if (ke.key === 'Tab' || ke.key.startsWith('Arrow')) this.hadKeyboard = true;
			if (ke.key === 'Escape' && this.activeAnchor) {
				const visible = this.host.tipElement !== null;
				this.hide();
				if (visible) {
					ke.preventDefault();
					ke.stopPropagation();
				}
			}
		};

		const onScroll = () => {
			if (this.activeAnchor) this.hide();
			else this.clearTimers();
		};

		const onHashchange = () => {
			this.noteRouteChange();
		};

		document.addEventListener('pointerover', onPointerover);
		document.addEventListener('pointerout', onPointerout);
		document.addEventListener('focusin', onFocusin);
		document.addEventListener('focusout', onFocusout);
		document.addEventListener('pointerdown', onPointerdown);
		window.addEventListener('keydown', onKeydownCapture, { capture: true });
		window.addEventListener('scroll', onScroll, { capture: true, passive: true });
		window.addEventListener('hashchange', onHashchange);

		if (initialTrigger && initialTrigger.anchor.isConnected) {
			if (initialTrigger.mode === 'keyboard') {
				this.hadKeyboard = true;
				if (document.activeElement && initialTrigger.anchor.contains(document.activeElement)) {
					this.show(initialTrigger.anchor, initialTrigger.memberId);
				}
			} else {
				this.#showTimer = setTimeout(() => {
					if (initialTrigger.anchor.isConnected && matchesHover(initialTrigger.anchor)) {
						this.show(initialTrigger.anchor, initialTrigger.memberId);
					}
				}, REMOTE_TIP_DELAY_MS);
			}
		}

		const detach = () => {
			this.clearTimers();
			clearRemoteTipAria(this.activeAnchor);
			this.activeAnchor = null;
			this.activeMemberId = null;
			document.removeEventListener('pointerover', onPointerover);
			document.removeEventListener('pointerout', onPointerout);
			document.removeEventListener('focusin', onFocusin);
			document.removeEventListener('focusout', onFocusout);
			document.removeEventListener('pointerdown', onPointerdown);
			window.removeEventListener('keydown', onKeydownCapture, { capture: true });
			window.removeEventListener('scroll', onScroll, { capture: true });
			window.removeEventListener('hashchange', onHashchange);
		};
		this.#detach = detach;
		return detach;
	}

	dispose(): void {
		this.#detach?.();
		this.#detach = undefined;
	}
}
