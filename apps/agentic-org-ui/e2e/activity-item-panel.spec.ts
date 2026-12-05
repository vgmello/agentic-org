import AxeBuilder from '@axe-core/playwright';
import { expect, test } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';

test('Activity opens a task in the item panel addressed by ?item= @webkit', async ({ page }) => {
	const pageErrors: string[] = [];
	page.on('pageerror', (err) => pageErrors.push(err.message));
	await page.setViewportSize({ width: 1280, height: 900 });
	await enterMockedOrganization(page, 'Acme Panel');
	await visit(page, '/activity');

	const activeCard = page.locator('a.assembly-chip[data-progress]').first();
	await expect(activeCard).toBeVisible();
	await expect(activeCard.getByRole('progressbar')).toBeAttached();
	await expect(page.getByTestId('assembly-total-time')).toBeVisible();

	const chip = page.locator('a.assembly-chip[href*="/work/"]').first();
	await expect(chip).toBeVisible();
	await expect(chip).toHaveAttribute('aria-haspopup', 'dialog');
	const ref = (await chip.getAttribute('href'))!.split('/work/')[1];
	await chip.focus();
	await page.keyboard.press('Enter');

	const panel = page.getByRole('dialog');
	await expect(page).toHaveURL(new RegExp(`/activity\\?item=${ref}$`));
	await expect(panel.getByRole('link', { name: 'Open full page' })).toHaveAttribute(
		'href',
		new RegExp(`/work/${ref}$`)
	);
	await expect(panel.getByTestId('panel-total-time')).toBeVisible();
	await expect(panel).toHaveAccessibleName(/\S/);
	await expect(panel).not.toHaveAccessibleName('Task');
	await expect.poll(() => panel.evaluate((el) => el.contains(document.activeElement))).toBe(true);
	if (process.env.PANEL_SHOT) await page.screenshot({ path: process.env.PANEL_SHOT });

	await page.keyboard.press('Escape');
	await expect(panel).toBeHidden();
	await expect(page).toHaveURL(/\/activity$/);
	await expect(chip).toBeFocused();

	// Reload with ?item= reopens it; Back closes it.
	await chip.click();
	await expect(panel).toBeVisible();
	await page.reload();
	await expect(
		page.getByRole('dialog').getByRole('link', { name: 'Open full page' })
	).toBeVisible();
	await page.goBack();
	await expect(page.getByRole('dialog')).toBeHidden();
	await expect(page).toHaveURL(/\/activity$/);

	await visit(page, '/activity?item=T-999999');
	await expect(page.getByRole('dialog', { name: "This task isn't available" })).toBeVisible();
	// Opened by load, so there is no opener: closing moves focus to the page heading, never the body.
	await page.keyboard.press('Escape');
	await expect(page.getByRole('dialog')).toBeHidden();
	await expect(page).toHaveURL(/\/activity$/);
	await expect.poll(() => page.evaluate(() => document.activeElement?.tagName)).toMatch(/^H[12]$/);

	expect(pageErrors).toEqual([]);
});

test('Activity Assembly line progress, Total time, reduced motion, and dark/light themes meet WCAG AA', async ({
	page
}) => {
	const pageErrors: string[] = [];
	page.on('pageerror', (err) => pageErrors.push(err.message));
	await page.setViewportSize({ width: 1440, height: 900 });
	await page.emulateMedia({ reducedMotion: 'reduce' });
	await enterMockedOrganization(page, 'Acme Assembly');
	await visit(page, '/activity');

	const activeCard = page.locator('a.assembly-chip[data-progress]').first();
	await expect(activeCard).toBeVisible();
	const fillTransition = await activeCard
		.locator('.chip-fill')
		.evaluate((el) => getComputedStyle(el).transitionDuration);
	expect(Number.parseFloat(fillTransition)).toBeLessThanOrEqual(0.001);

	if (process.env.SHOT_DIR) {
		await page.screenshot({ path: `${process.env.SHOT_DIR}/t-a324-assembly-dark.png` });
	}
	await activeCard.click();
	const panel = page.getByRole('dialog');
	await expect(panel).toBeVisible();
	await expect(panel.getByTestId('panel-total-time')).toBeVisible();
	await expect(panel.getByTestId('panel-effort')).toBeVisible();

	if (process.env.SHOT_DIR) {
		await page.screenshot({ path: `${process.env.SHOT_DIR}/t-a324-drawer-dark.png` });
	}
	const darkAxe = await new AxeBuilder({ page })
		.withTags(['wcag2a', 'wcag2aa', 'wcag21aa'])
		.analyze();
	expect(darkAxe.violations).toEqual([]);

	await page.keyboard.press('Escape');
	await expect(panel).toBeHidden();

	// Switch to Light theme (Report) and verify contrast + visual presentation
	await page.keyboard.press('ControlOrMeta+k');
	const cmdk = page.locator('.exec-cmdk-dialog');
	await expect(cmdk).toBeVisible();
	await cmdk.getByRole('combobox').fill('Theme: Report');
	await cmdk
		.getByRole('option')
		.filter({ has: page.locator('span', { hasText: /^Theme: Report$/ }) })
		.first()
		.click();
	await expect(page.locator('html')).toHaveAttribute('data-ui-theme', 'report');

	if (process.env.SHOT_DIR) {
		await page.screenshot({ path: `${process.env.SHOT_DIR}/t-a324-assembly-light.png` });
	}
	await activeCard.click();
	await expect(panel).toBeVisible();
	if (process.env.SHOT_DIR) {
		await page.screenshot({ path: `${process.env.SHOT_DIR}/t-a324-drawer-light.png` });
	}
	const lightAxe = await new AxeBuilder({ page })
		.withTags(['wcag2a', 'wcag2aa', 'wcag21aa'])
		.analyze();
	expect(lightAxe.violations).toEqual([]);

	// Verify Project Activity tab also opens task chips in place without leaving the tab.
	const projectHref = await panel.locator('dd a[href*="/projects/"]').first().getAttribute('href');
	expect(projectHref).toBeTruthy();
	await visit(page, `${projectHref}/activity`);
	const projChip = page.locator('a.assembly-chip[href*="/work/"]').first();
	await expect(projChip).toBeVisible();
	await projChip.click();
	await expect(page).toHaveURL(/\/projects\/[^/]+\/activity\?item=/);
	await expect(page.getByRole('dialog')).toBeVisible();

	expect(pageErrors).toEqual([]);
});
