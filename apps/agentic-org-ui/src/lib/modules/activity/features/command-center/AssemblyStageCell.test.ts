import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import AssemblyStageCell from './AssemblyStageCell.svelte';
import type { AssemblyChip } from './assembly-model';

function chip(extra: Partial<AssemblyChip>): AssemblyChip {
	return {
		id: 'w1',
		shortId: 'T-1',
		title: 'Ship the thing',
		stage: 'agents',
		href: '/work',
		tooltip: 'Ship the thing',
		...extra
	};
}

function html(c: AssemblyChip, stage: AssemblyChip['stage'] = 'agents') {
	return render(AssemblyStageCell, { props: { stage, chips: [c] } }).body;
}

describe('AssemblyStageCell progress', () => {
	it('renders a 3/4 chip as a 75% progress bar with the assignee agent', () => {
		const body = html(chip({ progressPct: 75, agentFirstName: 'Ada' }));
		expect(body).toContain('role="progressbar"');
		expect(body).toContain('aria-label="Ship the thing progress"');
		expect(body).toContain('aria-valuemin="0"');
		expect(body).toContain('aria-valuemax="100"');
		expect(body).toContain('aria-valuenow="75"');
		expect(body).toContain('width: 75%');
		expect(body).toMatch(/<span class="[^"]*chip-pct[^"]*" aria-hidden="true">75%<\/span>/);
		expect(body).toContain('>A</span>');
		expect(body).toContain('Ada');
	});

	it('renders no bar for a chip without a checklist', () => {
		const body = html(chip({}));
		expect(body).not.toContain('progressbar');
		expect(body).not.toContain('%</span>');
	});

	it('keeps a 0% checklist as a bar', () => {
		expect(html(chip({ progressPct: 0 }))).toContain('aria-valuenow="0"');
	});

	it('renders filling progress card with live time and aria-haspopup on /work/ links', () => {
		const body = html(
			chip({
				href: '/work/T-1',
				progressPct: 60,
				agentFirstName: 'Ada',
				totalSeconds: 5400,
				totalTimeLabel: '1.5h'
			})
		);
		expect(body).toContain('data-progress="60"');
		expect(body).toContain('data-active-card');
		expect(body).toContain('aria-haspopup="dialog"');
		expect(body).toContain('1.5h');
	});

	it('keeps queue and merged chips compact without active progress cards', () => {
		const queueBody = html(
			chip({ stage: 'queue', progressPct: 50, agentFirstName: 'Ada' }),
			'queue'
		);
		expect(queueBody).not.toContain('role="progressbar"');
		expect(queueBody).not.toContain('data-active-card');

		const mergedBody = html(
			chip({ stage: 'merged', href: '/work/T-1', progressPct: 100 }),
			'merged'
		);
		expect(mergedBody).not.toContain('role="progressbar"');
		expect(mergedBody).toContain('aria-haspopup="dialog"');
	});
});
