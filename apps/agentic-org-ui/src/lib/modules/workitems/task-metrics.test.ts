import { describe, expect, it } from 'vitest';
import {
	formatCompactDuration,
	formatTaskEffort,
	formatTaskEstimate,
	liveTaskTime,
	liveTaskTotalSeconds
} from './task-metrics';
import type { TaskTime } from './types';

describe('formatCompactDuration', () => {
	it('formats zero, sub-minute, minutes, hours, and days compactly', () => {
		expect(formatCompactDuration(0)).toBe('0m');
		expect(formatCompactDuration(-10)).toBe('0m');
		expect(formatCompactDuration(Number.NaN)).toBe('0m');
		expect(formatCompactDuration(30)).toBe('<1m');
		expect(formatCompactDuration(60)).toBe('1m');
		expect(formatCompactDuration(45 * 60)).toBe('45m');
		expect(formatCompactDuration(3600)).toBe('1h');
		expect(formatCompactDuration(5400)).toBe('1.5h');
		expect(formatCompactDuration(47 * 3600)).toBe('47h');
		expect(formatCompactDuration(48 * 3600)).toBe('2d');
		expect(formatCompactDuration(3.5 * 86400)).toBe('3.5d');
	});
});

describe('formatTaskEffort', () => {
	it('formats whole-point effort and returns null when unset or invalid', () => {
		expect(formatTaskEffort(1)).toBe('1 point');
		expect(formatTaskEffort(5)).toBe('5 points');
		expect(formatTaskEffort(0)).toBe('0 points');
		expect(formatTaskEffort(null)).toBeNull();
		expect(formatTaskEffort(undefined)).toBeNull();
		expect(formatTaskEffort(-2)).toBeNull();
	});
});

describe('formatTaskEstimate', () => {
	it('returns null when unsupported or empty', () => {
		expect(formatTaskEstimate(undefined)).toBeNull();
		expect(formatTaskEstimate(null)).toBeNull();
		expect(formatTaskEstimate({})).toBeNull();
		expect(
			formatTaskEstimate({
				estimate: { effort: '  ', costUsdCentsMin: null, costUsdCentsMax: null }
			})
		).toBeNull();
	});

	it('formats real request outcome estimates with effort and cost ranges', () => {
		expect(
			formatTaskEstimate({
				estimate: { effort: '2–3 days', costUsdCentsMin: 4000, costUsdCentsMax: 7550 }
			})
		).toBe('2–3 days · $40–$75.50');
		expect(
			formatTaskEstimate({
				estimate: { effort: '', costUsdCentsMin: 500, costUsdCentsMax: 500 }
			})
		).toBe('$5');
		expect(
			formatTaskEstimate({
				estimate: { effort: '3 points', costUsdCentsMin: null, costUsdCentsMax: 1200 }
			})
		).toBe('3 points · up to $12');
	});
});

describe('liveTaskTotalSeconds & liveTaskTime', () => {
	const base: TaskTime = {
		createdAt: '2026-12-05T00:00:00.000Z',
		startedAt: '2026-12-05T01:00:00.000Z',
		startUnavailable: false,
		open: true,
		leadSeconds: 3600,
		cycleSeconds: 0,
		waitingOnYouSeconds: 0,
		blockedSeconds: 0
	};

	it('ticks live from createdAt for open tasks and freezes to leadSeconds when closed', () => {
		const now = Date.parse('2026-12-05T02:30:00.000Z');
		expect(liveTaskTotalSeconds(base, now)).toBe(9000);
		expect(liveTaskTotalSeconds({ ...base, open: false, leadSeconds: 4200 }, now)).toBe(4200);
		expect(
			liveTaskTotalSeconds({ createdAt: 'not-a-date', open: true, leadSeconds: null }, now)
		).toBeNull();
	});

	it('updates open TaskTime leadSeconds and cycleSeconds live without mutating closed tasks', () => {
		const now = Date.parse('2026-12-05T02:30:00.000Z');
		const live = liveTaskTime(base, now);
		expect(live.leadSeconds).toBe(9000);
		expect(live.cycleSeconds).toBe(5400);

		const closed: TaskTime = { ...base, open: false, leadSeconds: 1800, cycleSeconds: 900 };
		expect(liveTaskTime(closed, now)).toBe(closed);
	});
});
