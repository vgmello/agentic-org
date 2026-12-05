import { expect, test } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';

// T-A325: typing @ in Ctrl+K looks people and agents up and opens their direct message.
test(
	'Ctrl+K @ lists people, filters by name, and Enter opens the DM',
	{ tag: '@webkit' },
	async ({ page }) => {
		const pageErrors: string[] = [];
		page.on('pageerror', (error) => pageErrors.push(error.message));

		await enterMockedOrganization(page);
		await page.keyboard.press('ControlOrMeta+k');
		const dialog = page.getByRole('dialog', { name: 'Command palette' });
		const input = dialog.getByRole('combobox');
		await expect(input).toBeFocused();

		await input.fill('@');
		const options = dialog.getByRole('option');
		await expect(options.first()).toBeVisible();
		expect(await options.count()).toBeGreaterThan(1);

		await input.fill('@ines');
		await expect(options).toHaveCount(1);
		await expect(options.first()).toContainText('Inês');

		await page.keyboard.press('ArrowDown');
		await page.keyboard.press('Enter');
		await expect(dialog).toBeHidden();
		await expect(page).toHaveURL(/\/chat\?c=c-dm-ines$/);

		// Escape still closes the palette from an @ query.
		await page.keyboard.press('ControlOrMeta+k');
		await dialog.getByRole('combobox').fill('@ve');
		await page.keyboard.press('Escape');
		await expect(dialog).toBeHidden();

		expect(pageErrors).toEqual([]);
	}
);
