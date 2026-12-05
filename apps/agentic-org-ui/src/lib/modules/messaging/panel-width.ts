import { appSession } from '$lib/platform/auth/app-session.svelte';

export const THREAD_PANEL_MIN_WIDTH = 380;
export const THREAD_PANEL_DEFAULT_WIDTH = 384;
export const THREAD_PANEL_STEP = 16;
export const CHAT_MAIN_MIN_WIDTH = 420;

const PANEL_WIDTH_KEY = 'agentic-org.chat.panelWidth';
const PANEL_WIDTH_CALLER_KEY = 'agentic-org.chat.panelWidth.__caller';

/** Maximum inline thread panel width that still leaves the conversation stream >= 420px wide. */
export function computeMaxPanelWidth(containerWidth: number, sidebarWidth: number): number {
	return Math.max(
		THREAD_PANEL_MIN_WIDTH,
		Math.floor(containerWidth - sidebarWidth - CHAT_MAIN_MIN_WIDTH)
	);
}

/** Clamps a desired thread panel width into `[THREAD_PANEL_MIN_WIDTH, maxWidth]`. */
export function clampPanelWidth(width: number, maxWidth: number): number {
	const upper = Math.max(THREAD_PANEL_MIN_WIDTH, Math.round(maxWidth));
	if (!Number.isFinite(width)) return THREAD_PANEL_DEFAULT_WIDTH;
	return Math.round(Math.min(upper, Math.max(THREAD_PANEL_MIN_WIDTH, width)));
}

function ensureCallerScope(): void {
	if (typeof window === 'undefined') return;
	const caller = appSession.callerScope;
	if (!caller) return;
	try {
		const stored = window.localStorage.getItem(PANEL_WIDTH_CALLER_KEY);
		if (stored && stored !== caller) clearPanelWidth();
		window.localStorage.setItem(PANEL_WIDTH_CALLER_KEY, caller);
	} catch {
		/* Ignore storage unavailability. */
	}
}

export function readPanelWidth(): number | null {
	if (typeof window === 'undefined') return null;
	ensureCallerScope();
	try {
		const raw = window.localStorage.getItem(PANEL_WIDTH_KEY);
		if (raw === null) return null;
		const parsed = Number(raw);
		return Number.isFinite(parsed) && parsed >= THREAD_PANEL_MIN_WIDTH ? Math.round(parsed) : null;
	} catch {
		return null;
	}
}

export function writePanelWidth(width: number): void {
	if (typeof window === 'undefined' || !Number.isFinite(width)) return;
	ensureCallerScope();
	const rounded = Math.max(THREAD_PANEL_MIN_WIDTH, Math.round(width));
	try {
		window.localStorage.setItem(PANEL_WIDTH_KEY, String(rounded));
	} catch {
		/* Width stays in memory for this visit if storage is unavailable. */
	}
}

export function clearPanelWidth(): void {
	if (typeof window === 'undefined') return;
	try {
		window.localStorage.removeItem(PANEL_WIDTH_KEY);
		window.localStorage.removeItem(PANEL_WIDTH_CALLER_KEY);
	} catch {
		/* Ignore storage unavailability. */
	}
}

appSession.onSessionEnded(() => {
	clearPanelWidth();
});
