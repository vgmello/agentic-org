import type { Locator, Page } from '@playwright/test';

/** Go to a page and wait until it is interactive (the app marks <html data-hydrated> once it has started). */
export async function visit(page: Page, url: string) {
	await page.goto(url);
	await page.locator('html[data-hydrated="true"]').waitFor();
}

/** Unfold the sidebar's Organization section (folded by default off its pages), as a person would. */
export async function openOrgNav(scope: Page | Locator) {
	const toggle = scope.getByTestId('organization-nav-section-toggle');
	if ((await toggle.getAttribute('aria-expanded')) === 'false') await toggle.click();
}
