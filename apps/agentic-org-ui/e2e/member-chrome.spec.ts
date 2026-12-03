import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { signInAsAdmin } from './web-session';
import { enterMockedOrganization } from './mock-organization';

// TASK-411 L6 / TASK-402: a plain member (not the owner, not an administrator, leads no team) sees no Hire or Add a
// person control on any surface. `?mock=as-leo` makes the viewer Leo, a sample person who leads no team
// (e2e/fakes/viewer-member.ts); the session fake's `admin` control drops the administrator flag. The owner runs the
// same steps first, so each negative is proven to bite.
const FORBIDDEN = /^(Hire an agent|Hire first agent|Add a person|Manage Members)$/;
const PAGES: [path: string, ready: (page: Page) => Promise<void>][] = [
	['/teams/members', (p) => expect(p.getByRole('main').getByRole('heading').first()).toBeVisible()],
	[
		'/teams/eng',
		(p) => expect(p.getByRole('heading', { name: 'Engineering', exact: true })).toBeVisible()
	],
	[
		'/teams/org-chart',
		(p) => expect(p.getByRole('heading', { name: /^Org chart/, level: 2 })).toBeVisible()
	],
	['/settings/agents', (p) => expect(p.getByRole('main')).toBeVisible()]
];

const forbiddenCount = async (page: Page) =>
	(
		await Promise.all(
			(['link', 'button', 'menuitem'] as const).map((role) =>
				page.getByRole(role, { name: FORBIDDEN }).count()
			)
		)
	).reduce((a, b) => a + b, 0);

async function walk(page: Page, query: string, plain: boolean) {
	for (const [path, ready] of PAGES) {
		await visit(page, `${path}${query}`);
		await ready(page);
		if (plain) await expect.poll(() => forbiddenCount(page), { message: path }).toBe(0);
		else await expect.poll(() => forbiddenCount(page), { message: path }).toBeGreaterThan(0);
	}

	// The sidebar footer names the role.
	await expect(page.getByText(plain ? 'You · Member' : 'You · Owner').first()).toBeVisible();
	await expect(page.getByText('You · Owner')).toHaveCount(plain ? 0 : 1);

	// The bar mounts the New menu headless (N opens capture), so its Hire and Add a person actions live in Ctrl+K.
	const palette = page.getByRole('dialog', { name: 'Command palette' });
	for (const [query, option] of [
		['hire', /^Hire an agent/],
		['add a person', /^Add a person/]
	] as const) {
		await page.keyboard.press('ControlOrMeta+k');
		const input = palette.getByRole('combobox');
		await expect(input).toBeFocused();
		await input.fill(query);
		const offered = palette.getByRole('option', { name: option });
		if (plain) await expect(offered).toHaveCount(0);
		else await expect(offered.first()).toBeVisible();
		await page.keyboard.press('Escape');
		await expect(palette).toBeHidden();
	}
}

test(
	'MEMBER-CHROME: a plain member sees no Hire, Add a person or Manage Members control; the owner does',
	{ tag: '@webkit' },
	async ({ page }) => {
		const pageErrors: string[] = [];
		page.on('pageerror', (error) => pageErrors.push(error.message));
		await signInAsAdmin(page, [
			{
				id: 'org-member-chrome',
				name: 'Member chrome',
				created_at: '2026-11-18T00:00:00Z',
				recovery: 'acknowledged'
			}
		]);
		await enterMockedOrganization(page, 'Member chrome');

		await walk(page, '', false);

		const caseId = (await page.context().cookies()).find((c) => c.name === 'p6_auth_case')?.value;
		const demoted = await page.context().request.post('/__p6-auth/control', {
			data: { id: caseId, action: 'admin', value: false }
		});
		expect(demoted.ok()).toBe(true);
		await walk(page, '?mock=as-leo', true);

		expect(pageErrors).toEqual([]);
	}
);
