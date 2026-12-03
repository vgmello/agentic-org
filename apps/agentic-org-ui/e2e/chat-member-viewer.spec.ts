import { expect, test } from '@playwright/test';
import { visit } from './ready';
import { enterMockedOrganization } from './mock-organization';

// TASK-419: a member who is not the owner reads Chat as herself. `?mock=as-sam` signs the viewer in as Sam.
test(
	'a plain member opens her own DM and sends in it; others’ conversations are not listed',
	{ tag: '@webkit' },
	async ({ page }) => {
		const pageErrors: string[] = [];
		page.on('pageerror', (err) => pageErrors.push(err.message));
		await enterMockedOrganization(page);
		await expect(page).toHaveURL(/\/teams\/members$/);
		await visit(page, '/chat?mock=as-sam');

		const links = page.getByTestId('conversation-link');
		const mine = links.and(page.locator('[data-conversation="c-dm-sam-noor"]'));
		await expect(mine).toContainText('Noor Haddad');
		await expect(page.locator('[data-conversation="c-dm-kai-mira"]')).toHaveCount(0);
		await expect(page.getByText('You read these as the owner.')).toHaveCount(0);

		await mine.click();
		await expect(page.getByTestId('reading-as-owner')).toHaveCount(0);
		const composer = page.getByTestId('composer');
		await expect(composer).toBeEditable();
		await composer.fill('Sam here, on it.');
		await composer.press('Enter');
		const sent = page.getByTestId('message').filter({ hasText: 'Sam here, on it.' });
		await expect(sent).toHaveCount(1);
		await expect(sent).toHaveAttribute('aria-label', /^Sam Okafor,/);
		expect(pageErrors).toEqual([]);
	}
);
