// Organization settings › Agent setup › Connections and Runtimes (T-A328 P4): reachable through the Agent setup
// sub-navigation, with the breadcrumb trail; Add connection opens the wizard for the owner only.
import { expect, test, type Page } from '@playwright/test';
import { serveAgentSetupReads } from './fakes/agent-setup-reads';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { signInAsAdmin } from './web-session';

async function open(page: Page, path = '/settings/agents') {
	const errors: string[] = [];
	page.on('pageerror', (error) => errors.push(error.message));
	await serveAgentSetupReads(page);
	await signInAsAdmin(page, [
		{
			id: 'org-agent-pages',
			name: 'Lumen Labs',
			created_at: '2026-11-19T00:00:00Z',
			recovery: 'acknowledged'
		}
	]);
	await enterMockedOrganization(page, 'Lumen Labs');
	await visit(page, path);
	return errors;
}

const subNav = (page: Page) => page.getByRole('navigation', { name: 'Agent setup' });

test('Agent setup sub-pages: Connections and Runtimes open from the sub-navigation @webkit', async ({
	page
}) => {
	const errors = await open(page);
	await subNav(page).getByRole('link', { name: 'Connections' }).click();
	await expect(page).toHaveURL(/\/settings\/agents\/connections$/);
	await expect(subNav(page).getByRole('link', { name: 'Connections' })).toHaveAttribute(
		'aria-current',
		'page'
	);
	const crumbs = page.getByRole('navigation', { name: 'Breadcrumb' });
	await expect(crumbs).toContainText('Organization');
	await expect(crumbs.getByRole('link', { name: 'Agents' })).toBeVisible();
	await expect(page.locator('main li[data-connection="conn-claude"]')).toBeVisible();

	const add = page.getByRole('button', { name: 'Add connection' });
	await add.focus();
	await page.keyboard.press('Enter');
	await expect(page.getByRole('dialog')).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(page.getByRole('dialog')).toBeHidden();
	await expect(add).toBeFocused();

	await subNav(page).getByRole('link', { name: 'Runtimes' }).click();
	await expect(page).toHaveURL(/\/settings\/agents\/runtimes$/);
	await expect(page.getByRole('heading', { name: 'Standard' })).toBeVisible();
	expect(errors).toEqual([]);
});

test('Agent setup Connections: a plain member sees no Add connection', async ({ page }) => {
	const errors = await open(page, '/settings/agents/connections?mock=as-leo');
	await expect(page.locator('main li[data-connection="conn-claude"]')).toBeVisible();
	await expect(page.getByRole('button', { name: 'Add connection' })).toHaveCount(0);
	expect(errors).toEqual([]);
});
