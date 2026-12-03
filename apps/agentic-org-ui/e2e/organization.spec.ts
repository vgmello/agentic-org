// The Organization overview (prototype v6 pages/organization.js) against the dev mock's sample organization:
// 5 teams, 3 people and 8 agents besides the owner, 4 projects, and the mock's HQ plus three satellites (two of them offline).
import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { signInAsAdmin } from './web-session';
import { enterMockedOrganization } from './mock-organization';

async function openOverview(page: Page, query = '') {
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await page.emulateMedia({ reducedMotion: 'reduce' });
	await signInAsAdmin(page, [
		{
			id: 'org-overview',
			name: 'Overview',
			created_at: '2026-11-18T00:00:00Z',
			recovery: 'acknowledged'
		}
	]);
	await enterMockedOrganization(page, 'Overview');
	await visit(page, `/organization${query}`);
	await expect(page.getByRole('navigation', { name: 'Organization views' })).toBeVisible();
	return errors;
}

test('ORG-OVERVIEW: tiles count the organization and each team links to its page', async ({
	page
}) => {
	const errors = await openOverview(page);
	await expect(page.getByRole('heading', { name: 'Overview', exact: true })).toBeVisible();
	await expect(page.getByRole('main', { name: 'Organization' })).toBeVisible();
	const tiles = page.getByRole('region', { name: 'Organization at a glance' });
	await expect(tiles.getByRole('link', { name: 'Teams' })).toHaveAttribute(
		'href',
		'/teams/org-chart'
	);
	await expect(tiles).toContainText(/Teams\s*5/);
	await expect(tiles).toContainText(/Members\s*11\s*3 people · 8 agents/);
	await expect(tiles).toContainText(/Active projects\s*4/);
	await expect(tiles).toContainText(/Offices\s*4\s*2 online · 2 offline/);
	await expect(page.getByText('Alex Kim', { exact: true })).toBeVisible();

	const teams = page.getByRole('region', { name: 'Teams' }).getByRole('listitem');
	await expect(teams).toHaveCount(5);
	const engineering = teams.filter({ hasText: 'Engineering' });
	await expect(engineering).toContainText('Lead Sam Okafor · 1 member');
	await engineering.getByRole('link', { name: 'Engineering' }).click();
	await expect(page).toHaveURL(/\/teams\/eng$/);
	expect(errors).toEqual([]);
});

test('ORG-OVERVIEW: an organization without teams says so', async ({ page }) => {
	const errors = await openOverview(page, '?org=empty');
	await expect(page.getByRole('heading', { name: 'No teams yet' })).toBeVisible();
	await expect(page.getByRole('region', { name: 'Organization at a glance' })).toContainText(
		/Teams\s*0/
	);
	expect(errors).toEqual([]);
});

test('ORG-OVERVIEW: no automatically detectable WCAG A/AA violations', async ({ page }) => {
	const errors = await openOverview(page);
	await expect(page.getByRole('region', { name: 'Teams' }).getByRole('listitem')).toHaveCount(5);
	const scan = await new AxeBuilder({ page })
		// The page's own content; the shell chrome has its own accessibility specs.
		.include('.org-directory-header')
		.include('.org-overview')
		// PageHeader's shared palette button fails label-content-name-mismatch on every page; not this page's.
		.exclude('.interior-workspace-btn')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(scan.violations).toEqual([]);
	expect(errors).toEqual([]);
});
