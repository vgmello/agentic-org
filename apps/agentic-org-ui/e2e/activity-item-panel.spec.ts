import { expect, test } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';

test('Activity opens a task in the item panel addressed by ?item= @webkit', async ({ page }) => {
	const pageErrors: string[] = [];
	page.on('pageerror', (err) => pageErrors.push(err.message));
	await page.setViewportSize({ width: 1280, height: 900 });
	await enterMockedOrganization(page, 'Acme Panel');
	await visit(page, '/activity');

	const chip = page.locator('a.assembly-chip').first();
	await expect(chip).toBeVisible();
	const ref = (await chip.getAttribute('href'))!.split('/work/')[1];
	await chip.focus();
	await page.keyboard.press('Enter');

	const panel = page.getByRole('dialog');
	await expect(page).toHaveURL(new RegExp(`/activity\\?item=${ref}$`));
	await expect(panel.getByRole('link', { name: 'Open full page' })).toHaveAttribute(
		'href',
		new RegExp(`/work/${ref}$`)
	);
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
