import { expect, test } from '@playwright/test';
import { visit } from './ready';
import { enterMockedOrganization } from './mock-organization';

// TASK-156: the font chosen in Settings › Appearance is saved on this browser and survives a reload.
test('Manrope chosen in Appearance is used after a reload', async ({ page }) => {
	const pageErrors: string[] = [];
	page.on('pageerror', (err) => pageErrors.push(err.message));
	await enterMockedOrganization(page, 'Font reference');

	await visit(page, '/settings');
	await page.getByTestId('font-option-manrope').check();
	await page.reload();

	await expect(page.locator('html')).toHaveAttribute('data-font', 'manrope');
	await expect(page.getByTestId('font-option-manrope')).toBeChecked();
	const font = await page.evaluate(async () => {
		const faces = await document.fonts.load('500 16px Manrope');
		return {
			family: getComputedStyle(document.body).fontFamily,
			loaded: faces.some((face) => face.status === 'loaded')
		};
	});
	expect(font.family).toMatch(/^"?Manrope/);
	expect(font.loaded).toBe(true);
	expect(pageErrors).toEqual([]);
});
