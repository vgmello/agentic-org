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

function html(c: AssemblyChip) {
	return render(AssemblyStageCell, { props: { stage: 'agents', chips: [c] } }).body;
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
});
