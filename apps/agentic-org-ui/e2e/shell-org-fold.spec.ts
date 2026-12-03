import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { enterMockedOrganization } from './mock-organization';

test.beforeEach(async ({ page }) => {
	await enterMockedOrganization(page);
});

const nav = (page: Page) => page.getByRole('navigation', { name: 'Main' });

test(
	'the Organization nav starts folded off its pages, keeps focus on its button and persists across reloads',
	{ tag: '@webkit' },
	async ({ page }) => {
		await page.setViewportSize({ width: 1280, height: 800 });
		await visit(page, '/home');
		const toggle = page.getByTestId('organization-nav-section-toggle');
		const teams = nav(page).getByRole('link', { name: 'Teams' });
		await expect(toggle).toHaveAttribute('aria-expanded', 'false');
		await expect(teams).toBeHidden();

		await toggle.click();
		await expect(toggle).toHaveAttribute('aria-expanded', 'true');
		await expect(toggle).toBeFocused();
		await expect(teams).toBeVisible();

		await page.reload();
		await expect(toggle).toHaveAttribute('aria-expanded', 'true');
		await expect(teams).toBeVisible();

		await toggle.click();
		await expect(toggle).toBeFocused();
		await expect(teams).toBeHidden();
	}
);

test('landing on an Organization page opens the nav for that visit only', async ({ page }) => {
	await page.setViewportSize({ width: 1280, height: 800 });
	const toggle = page.getByTestId('organization-nav-section-toggle');
	await visit(page, '/teams');
	await expect(toggle).toHaveAttribute('aria-expanded', 'true');
	await visit(page, '/home');
	await expect(toggle).toHaveAttribute('aria-expanded', 'false');
});

test('navigating in-app to an Organization page reveals its link', async ({ page }) => {
	await page.setViewportSize({ width: 1280, height: 800 });
	await visit(page, '/home');
	const teams = nav(page).getByRole('link', { name: 'Teams' });
	await expect(teams).toBeHidden();
	await page.keyboard.press('ControlOrMeta+k');
	const dialog = page.getByRole('dialog', { name: 'Command palette' });
	await dialog.getByRole('combobox').fill('Go to Teams');
	await page.keyboard.press('Enter');
	await expect(page).toHaveURL(/\/teams$/);
	await expect(teams).toBeVisible();
});

test('the Tess shortcut stays visible in the sidebar footer on a short window', async ({
	page
}) => {
	await page.setViewportSize({ width: 1280, height: 420 });
	await expect(page.getByRole('button', { name: /^Tess — Chief of staff/ })).toBeInViewport();
});
