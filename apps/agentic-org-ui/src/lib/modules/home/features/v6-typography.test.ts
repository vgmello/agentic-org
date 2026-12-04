import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const UI_ROOT = resolve(import.meta.dirname, '../../../../..');
const readUi = (rel: string) => readFileSync(resolve(UI_ROOT, rel), 'utf8');

describe('v6 prototype typography parity across themes (T-A690)', () => {
	it('defines shared v6 Inter and Manrope typography tokens and body/time defaults without changing html font-size', () => {
		const appCss = readUi('src/app.css');

		expect(appCss).toContain('--font-display: var(--font-sans-active);');
		expect(appCss).toContain('--fw-display: 600;');
		expect(appCss).toContain('--fw-heading: 600;');
		expect(appCss).toContain('--fw-kpi: 500;');
		expect(appCss).toContain('--fw-item: 500;');
		expect(appCss).toContain('--fs-base: 0.875rem;');
		expect(appCss).toContain('--fs-xl: clamp(1.5rem, 2.2vw, 1.875rem);');
		expect(appCss).toContain('--fs-kpi: 2.125rem;');

		expect(appCss).toContain("html[data-font='manrope']");
		expect(appCss).toContain('--fw-display: 500;');
		expect(appCss).toContain('--fw-heading: 500;');
		expect(appCss).toContain('--fw-kpi: 350;');

		expect(appCss).toContain('font-size: var(--fs-base);');
		expect(appCss).toContain('line-height: 1.5;');
		expect(appCss).toContain('font-variant-numeric: tabular-nums;');
	});

	it('binds base and Report theme typography tokens to the shared v6 scale without drifting H1/KPI overrides', () => {
		const base = readUi('src/lib/styles/themes/base.css');
		const report = readUi('src/lib/styles/themes/report.css');
		const reportDark = readUi('src/lib/styles/themes/report-dark.css');

		expect(base).toContain('--exec-section-title-weight: var(--fw-heading);');
		expect(base).toContain('--exec-spot-title-size: clamp(1.25rem, 1.8vw, 1.5rem);');
		expect(base).toContain('--exec-kpi-num-size: clamp(1.625rem, 2vw, var(--fs-kpi));');
		expect(base).toContain('--exec-kpi-num-weight: var(--fw-kpi);');
		expect(base).toContain('--exec-kpi-sub-lbl-size: var(--fs-xs);');

		expect(report).toContain('--exec-logo-tracking: var(--ls-display);');
		expect(report).toContain('--exec-section-title-size: var(--section-title-size);');
		expect(report).toContain('--exec-section-title-weight: var(--fw-heading);');
		expect(report).not.toContain('--exec-h1-size: clamp(1.55rem');
		expect(report).not.toContain('--exec-kpi-num-size: 2.35rem;');
		expect(report).toContain('font-family: var(--font-mono);');
		expect(reportDark).toContain('--exec-logo-tracking: var(--ls-display);');
	});
});
