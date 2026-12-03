import { expect, test } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';

test.beforeEach(async ({ page }) => {
	await enterMockedOrganization(page);
});

test(
	'the Organization nav folds, keeps focus on its button and persists across reloads',
	{ tag: '@webkit' },
	async ({ page }) => {
		await page.setViewportSize({ width: 1280, height: 800 });
		const toggle = page.getByTestId('organization-nav-section-toggle');
		const teams = page
			.getByRole('navigation', { name: 'Main' })
			.getByRole('link', { name: 'Teams' });
		await expect(toggle).toHaveAttribute('aria-expanded', 'true');
		await expect(teams).toBeVisible();

		await toggle.click();
		await expect(toggle).toHaveAttribute('aria-expanded', 'false');
		await expect(toggle).toBeFocused();
		await expect(teams).toBeHidden();

		await page.reload();
		await expect(toggle).toHaveAttribute('aria-expanded', 'false');
		await expect(teams).toBeHidden();

		await toggle.click();
		await expect(toggle).toBeFocused();
		await expect(teams).toBeVisible();
	}
);

test('the Tess shortcut stays visible in the sidebar footer on a short window', async ({
	page
}) => {
	await page.setViewportSize({ width: 1280, height: 420 });
	await expect(page.getByRole('button', { name: /^Tess — Chief of staff/ })).toBeInViewport();
});
