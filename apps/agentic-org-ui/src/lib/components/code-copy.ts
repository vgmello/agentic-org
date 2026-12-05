/**
 * Safe clipboard write and timed copy-feedback state for code blocks.
 * Never throws or leaks unhandled rejections when Clipboard API is unavailable or denied.
 */

export type CopyFeedback = 'idle' | 'copied' | 'failed';

export async function writeClipboardText(text: string): Promise<boolean> {
	try {
		if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
			await navigator.clipboard.writeText(text);
			return true;
		}
	} catch {
		// Fall through to legacy selection fallback when Clipboard API rejects.
	}
	if (typeof document === 'undefined' || typeof document.execCommand !== 'function') {
		return false;
	}
	const textarea = document.createElement('textarea');
	textarea.value = text;
	textarea.setAttribute('readonly', '');
	textarea.style.position = 'fixed';
	textarea.style.opacity = '0';
	textarea.style.pointerEvents = 'none';
	document.body.appendChild(textarea);
	try {
		textarea.select();
		return document.execCommand('copy');
	} catch {
		return false;
	} finally {
		textarea.remove();
	}
}

export interface CopyFeedbackState {
	feedback: CopyFeedback;
	announcement: string;
}

export function createCopyController(options: {
	onChange: (state: CopyFeedbackState) => void;
	write?: (text: string) => Promise<boolean>;
	resetMs?: number;
}) {
	const write = options.write ?? writeClipboardText;
	const resetMs = options.resetMs ?? 1500;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let destroyed = false;
	let attempt = 0;

	function clearTimer() {
		if (timer !== undefined) {
			clearTimeout(timer);
			timer = undefined;
		}
	}

	async function copy(text: string): Promise<boolean> {
		clearTimer();
		const callAttempt = ++attempt;
		// Alternating NBSP forces screen readers to re-announce repeated clicks.
		const suffix = callAttempt % 2 === 0 ? '\u00A0' : '';
		let ok = false;
		try {
			ok = await write(text);
		} catch {
			ok = false;
		}
		if (destroyed || callAttempt !== attempt) return ok;
		options.onChange({
			feedback: ok ? 'copied' : 'failed',
			announcement: `${ok ? 'Copied' : 'Copy failed'}${suffix}`
		});
		timer = setTimeout(() => {
			timer = undefined;
			if (destroyed || callAttempt !== attempt) return;
			options.onChange({ feedback: 'idle', announcement: '' });
		}, resetMs);
		return ok;
	}

	function dispose() {
		destroyed = true;
		clearTimer();
	}

	return { copy, dispose };
}
