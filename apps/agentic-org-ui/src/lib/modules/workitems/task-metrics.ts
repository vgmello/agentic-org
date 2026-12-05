import type { RequestOutcome, TaskTime } from './types';

/**
 * Compact duration for chips, progress summaries, and task detail rows (e.g. `<1m`, `45m`, `1.5h`,
 * `2h`, `3.5d`). Never invents positive duration for negative or non-finite inputs.
 */
export function formatCompactDuration(seconds: number): string {
	if (!Number.isFinite(seconds) || seconds <= 0) return '0m';
	if (seconds < 60) return '<1m';
	if (seconds < 3600) return `${Math.floor(seconds / 60)}m`;
	if (seconds < 48 * 3600) {
		const rounded = Math.round((seconds / 3600) * 10) / 10;
		return Number.isInteger(rounded) ? `${rounded}h` : `${rounded.toFixed(1)}h`;
	}
	const days = Math.round((seconds / 86400) * 10) / 10;
	return Number.isInteger(days) ? `${days}d` : `${days.toFixed(1)}d`;
}

/** Whole-point effort backed by `TaskView.effort`; `null` when unset so UI omits it. */
export function formatTaskEffort(effort: number | null | undefined): string | null {
	if (effort === null || effort === undefined || !Number.isFinite(effort) || effort < 0) {
		return null;
	}
	return `${effort} ${effort === 1 ? 'point' : 'points'}`;
}

function formatCentsUsd(cents: number): string {
	const dollars = cents / 100;
	return Number.isInteger(dollars) ? `$${dollars}` : `$${dollars.toFixed(2)}`;
}

/**
 * Real backend estimate when present (currently scoped request outcomes carry `estimate`); returns
 * `null` when unsupported or absent so UI omits the row rather than inventing fake values.
 */
export function formatTaskEstimate(
	outcome: Pick<RequestOutcome, 'estimate'> | null | undefined
): string | null {
	const est = outcome?.estimate;
	if (!est) return null;
	const parts: string[] = [];
	const effort = est.effort?.trim();
	if (effort) parts.push(effort);
	const lo = est.costUsdCentsMin;
	const hi = est.costUsdCentsMax;
	if (lo !== null && hi !== null) {
		parts.push(lo === hi ? formatCentsUsd(lo) : `${formatCentsUsd(lo)}–${formatCentsUsd(hi)}`);
	} else if (lo !== null) {
		parts.push(`from ${formatCentsUsd(lo)}`);
	} else if (hi !== null) {
		parts.push(`up to ${formatCentsUsd(hi)}`);
	}
	return parts.length > 0 ? parts.join(' · ') : null;
}

/**
 * Live elapsed seconds for a task backed by real timestamps: ticks against `nowMs` while open, and
 * uses the recorded duration (`leadSeconds`) once closed. Returns `null` when unavailable.
 */
export function liveTaskTotalSeconds(
	time: Pick<TaskTime, 'createdAt' | 'open' | 'leadSeconds'>,
	nowMs: number
): number | null {
	if (time.open) {
		const createdMs = Date.parse(time.createdAt);
		if (Number.isFinite(createdMs) && Number.isFinite(nowMs)) {
			return Math.max(0, Math.floor((nowMs - createdMs) / 1000));
		}
	}
	return time.leadSeconds !== null && Number.isFinite(time.leadSeconds) && time.leadSeconds >= 0
		? Math.floor(time.leadSeconds)
		: null;
}

/**
 * Live task time snapshot for `Cost and time` so open task lead/cycle durations advance while open.
 */
export function liveTaskTime(time: TaskTime, nowMs: number): TaskTime {
	if (!time.open || !Number.isFinite(nowMs)) return time;
	const createdMs = Date.parse(time.createdAt);
	const leadSeconds = Number.isFinite(createdMs)
		? Math.max(0, Math.floor((nowMs - createdMs) / 1000))
		: time.leadSeconds;
	const startedMs = time.startedAt ? Date.parse(time.startedAt) : Number.NaN;
	const cycleSeconds = Number.isFinite(startedMs)
		? Math.max(0, Math.floor((nowMs - startedMs) / 1000))
		: time.cycleSeconds;
	return { ...time, leadSeconds, cycleSeconds };
}
