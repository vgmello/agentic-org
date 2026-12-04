import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const UI_ROOT = resolve(import.meta.dirname, '../../../../..');
const readUi = (rel: string) => readFileSync(resolve(UI_ROOT, rel), 'utf8');

describe('Ocean unslop polish, 7px/5px radii, and flat Executive digest (T-A679)', () => {
	it('aligns Ocean radii to 7px/5px and uses flat stepped navy surfaces without dot-grid, aurora orbs, sheen, or bar gradients', () => {
		const ocean = readUi('src/lib/styles/themes/ocean.css');

		expect(ocean).toContain('--ocean-canvas: #08101e;');
		expect(ocean).toContain('--ocean-rail: #0b1424;');
		expect(ocean).toContain('--ocean-panel: #0f1a2e;');
		expect(ocean).toContain('--ocean-well: #14223a;');
		expect(ocean).toContain('--ocean-selected: #1c314d;');

		expect(ocean).toContain('--exec-panel-radius: 7px;');
		expect(ocean).toContain('--exec-inset-radius: 7px;');
		expect(ocean).toContain('--exec-memo-radius: 7px;');
		expect(ocean).toContain('--exec-cmdk-dialog-radius: 7px;');
		expect(ocean).toContain('--exec-ctrl-radius: 5px;');
		expect(ocean).toContain('--exec-sm-radius: 5px;');
		expect(ocean).toContain('--exec-cmdk-kbd-radius: 5px;');
		expect(ocean).toContain('--exec-cta-glass-radius: 5px;');
		expect(ocean).not.toContain('--ocean-glass-');
		expect(ocean).not.toContain('--exec-cos-rule');

		expect(ocean).toContain('--exec-spot-accent-display: none;');
		expect(ocean).toContain('--exec-cos-bg: var(--ocean-rail);');
		expect(ocean).toContain('--tone-accent-bar: #38bdf8;');
		expect(ocean).toContain('--tone-ok-bar: #34d399;');
		expect(ocean).toContain('--exec-bar-budget: var(--tone-accent);');
		expect(ocean).toContain('--exec-seg-queued: var(--tone-queued);');

		expect(ocean).not.toContain('radial-gradient');
		expect(ocean).not.toContain('backdrop-filter: blur(');
		expect(ocean).toContain(':is(.exec-cta .exec-cta-fill, .exec-cta .exec-cta-sheen)');
	});

	it('removes the left blue accent bar from Executive digest memo across base, report, and report-dark themes', () => {
		const base = readUi('src/lib/styles/themes/base.css');
		const report = readUi('src/lib/styles/themes/report.css');
		const reportDark = readUi('src/lib/styles/themes/report-dark.css');

		expect(base).toContain('--exec-memo-shadow: inset 0 0 0 1px var(--exec-cos-border);');
		expect(base).not.toContain('inset 3px 0 0 var(--exec-cos-rule)');
		expect(report).toContain('--exec-memo-shadow: inset 0 0 0 1px #e2e7ef;');
		expect(report).toContain('--exec-memo-radius: 4px;');
		expect(reportDark).toMatch(/--exec-memo-shadow:\s*inset 0 0 0 1px\b/);
		expect(reportDark).not.toContain('inset 3px 0 0');
	});

	it('removes greeting copy, decorative Home sparkles, and TrendChart area gradient', () => {
		const homePage = readUi('src/routes/(shell)/home/+page.svelte');
		const briefCard = readUi('src/lib/modules/home/features/ExecutiveBriefCard.svelte');
		const highlights = readUi('src/lib/modules/home/features/BriefHighlights.svelte');
		const dayOne = readUi('src/lib/modules/home/features/HomeDayOne.svelte');
		const ctxPanel = readUi('src/lib/modules/home/features/SpotlightContextPanel.svelte');
		const trendChart = readUi('src/lib/modules/costs/features/insights/TrendChart.svelte');

		expect(homePage).not.toContain('greetingForHour');
		expect(homePage).not.toContain('Good morning');
		expect(briefCard).not.toContain('Sparkles');
		expect(highlights).not.toContain('Sparkles');
		expect(dayOne).not.toContain('Sparkles');
		expect(ctxPanel).not.toContain('Sparkles');
		expect(trendChart).not.toContain('<linearGradient');
	});
});
