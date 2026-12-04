export interface RemoteTipTrigger {
	anchor: HTMLElement;
	memberId: string;
	mode: 'pointer' | 'keyboard';
}

function matchesFocusVisible(el: Element): boolean {
	try {
		return el.matches(':focus-visible');
	} catch {
		return false;
	}
}

export function isNonTabbableFocusTarget(target: Element): boolean {
	const attrTarget = target.getAttribute?.('tabindex');
	if (attrTarget !== null && attrTarget !== undefined && Number(attrTarget) < 0) return true;
	if (typeof HTMLElement !== 'undefined' && target instanceof HTMLElement && target.tabIndex < 0) {
		return true;
	}
	return false;
}

/**
 * Lightweight delegated bootstrap so the shell bundle does not eagerly pay for the remote hover
 * card chunk; loads `RemoteMemberTooltip.svelte` on the first hover or keyboard focus of any
 * `[data-remote-tip]` trigger.
 */
export function attachRemoteTipBootstrap(onActivate: (trigger: RemoteTipTrigger) => void): {
	dispose: () => void;
	resetKeyboard: () => void;
} {
	if (typeof document === 'undefined') {
		return { dispose: () => {}, resetKeyboard: () => {} };
	}
	let hadKeyboard = false;
	let activated = false;

	const trigger = (anchor: HTMLElement, mode: 'pointer' | 'keyboard') => {
		const memberId = anchor.dataset?.remoteTip;
		if (!memberId || activated) return;
		activated = true;
		cleanup();
		onActivate({ anchor, memberId, mode });
	};

	const onKeydown = (e: KeyboardEvent) => {
		if (e.key === 'Tab' || e.key.startsWith('Arrow')) hadKeyboard = true;
	};
	const onPointerdown = () => {
		hadKeyboard = false;
	};
	const onPointerover = (e: PointerEvent) => {
		if (e.pointerType === 'touch') return;
		const target = e.target as Element | null;
		const trig = target?.closest?.<HTMLElement>('[data-remote-tip]');
		if (trig) trigger(trig, 'pointer');
	};
	const onFocusin = (e: FocusEvent) => {
		const target = e.target as Element | null;
		if (!target || (!hadKeyboard && !matchesFocusVisible(target))) return;
		const trig = target.closest?.<HTMLElement>('[data-remote-tip]');
		if (!trig || isNonTabbableFocusTarget(target)) return;
		trigger(trig, 'keyboard');
	};

	const cleanup = () => {
		document.removeEventListener('keydown', onKeydown);
		document.removeEventListener('pointerdown', onPointerdown);
		document.removeEventListener('pointerover', onPointerover);
		document.removeEventListener('focusin', onFocusin);
	};

	document.addEventListener('keydown', onKeydown);
	document.addEventListener('pointerdown', onPointerdown);
	document.addEventListener('pointerover', onPointerover);
	document.addEventListener('focusin', onFocusin);

	return {
		dispose: cleanup,
		resetKeyboard: () => {
			hadKeyboard = false;
		}
	};
}
