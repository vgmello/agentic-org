import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import TaskEffortTimeRows from './TaskEffortTimeRows.svelte';
import type { TaskDetail } from '../../types';

type MetricsTask = Pick<TaskDetail, 'ref' | 'effort' | 'request' | 'time'>;

function makeTask(overrides: Partial<MetricsTask> = {}): MetricsTask {
	return {
		ref: 'T-A42',
		effort: 5,
		time: {
			createdAt: '2026-12-05T00:00:00.000Z',
			startedAt: null,
			startUnavailable: false,
			open: false,
			leadSeconds: 5400,
			cycleSeconds: null,
			waitingOnYouSeconds: 0,
			blockedSeconds: 0
		},
		...overrides
	};
}

describe('TaskEffortTimeRows', () => {
	it('renders Effort and Total time and omits Estimate when unsupported', () => {
		const { body } = render(TaskEffortTimeRows, {
			props: { task: makeTask(), variant: 'side' }
		});
		expect(body).toContain('Effort');
		expect(body).toContain('5 points');
		expect(body).toContain('Total time');
		expect(body).toContain('1.5h');
		expect(body).toContain('data-work-total-time="T-A42"');
		expect(body).not.toContain('Estimate');
	});

	it('renders real Estimate when present on a scoped request outcome', () => {
		const { body } = render(TaskEffortTimeRows, {
			props: {
				task: makeTask({
					effort: null,
					request: {
						text: 'Add feature',
						routeReason: null,
						routingSource: null,
						outcome: {
							docs: [],
							draftTasks: [],
							estimate: { effort: '3 days', costUsdCentsMin: 2000, costUsdCentsMax: 4000 },
							recorded: {
								at: '2026-12-05T00:00:00.000Z',
								by: { id: 'a1', name: 'Ada', kind: 'agent' }
							}
						},
						declineReason: null,
						mergedInto: null,
						created: []
					}
				}),
				variant: 'panel'
			}
		});
		expect(body).not.toContain('Effort');
		expect(body).toContain('Estimate');
		expect(body).toContain('3 days · $20–$40');
		expect(body).toContain('data-testid="panel-total-time"');
	});

	it('emits a complete Total time title tooltip for open tasks under 60 seconds', () => {
		const { body } = render(TaskEffortTimeRows, {
			props: {
				task: makeTask({
					time: {
						createdAt: new Date(Date.now() - 15_000).toISOString(),
						startedAt: null,
						startUnavailable: false,
						open: true,
						leadSeconds: 15,
						cycleSeconds: null,
						waitingOnYouSeconds: 0,
						blockedSeconds: 0
					}
				}),
				variant: 'side'
			}
		});
		expect(body).toContain('Total time');
		expect(body).toContain('title="0 minutes so far"');
		expect(body).not.toContain('title=" so far"');
	});

	it('gracefully omits Effort, Estimate, and Total time when all are unavailable', () => {
		const { body } = render(TaskEffortTimeRows, {
			props: {
				task: makeTask({
					effort: null,
					time: {
						createdAt: 'invalid',
						startedAt: null,
						startUnavailable: false,
						open: false,
						leadSeconds: null,
						cycleSeconds: null,
						waitingOnYouSeconds: 0,
						blockedSeconds: 0
					}
				}),
				variant: 'panel'
			}
		});
		expect(body).not.toContain('Effort');
		expect(body).not.toContain('Estimate');
		expect(body).not.toContain('Total time');
	});
});
