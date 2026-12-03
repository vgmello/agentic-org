import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { signInAsAdmin } from './web-session';
import { enterMockedOrganization } from './mock-organization';

// TASK-411 L6 / TASK-402: a plain member (not the owner or administrator) sees no Hire or Add a person control on any
// surface. `?mock=viewer` makes the signed-in viewer a plain member of the mocked organization
// (e2e/fakes/viewer-member.ts: the mock has no signed-in HUMAN member account, so the viewer id is one that matches
// no member). The switch is read from the address at call time, so every page is opened with it (a full load).
const MEMBER = '?mock=viewer';
const FORBIDDEN = /^(Hire an agent|Hire first agent|Add a person|Manage Members)$/;

async function openAsMember(page: Page, path: string) {
	await visit(page, `${path}${MEMBER}`);
}

/** No link, button or menu item anywhere on the page offers Hire / Add a person / Manage Members. */
async function expectNoHireOrAdd(page: Page) {
	for (const role of ['link', 'button', 'menuitem'] as const) {
		await expect(page.getByRole(role, { name: FORBIDDEN })).toHaveCount(0);
	}
}

test('MEMBER-CHROME: a plain member sees no Hire, Add a person or Manage Members control anywhere', async ({
	page
}) => {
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

	// Home, with the sidebar footer: the plain member is not "You · Owner".
	await openAsMember(page, '/home');
	await expect(page.getByRole('main')).toBeVisible();
	await expectNoHireOrAdd(page);
	await expect(page.getByRole('button', { name: /You · Owner/ })).toHaveCount(0);
	await expect(page.getByText('You · Owner')).toHaveCount(0);

	// Members directory.
	await openAsMember(page, '/teams/members');
	await expect(page.getByRole('main').getByRole('heading').first()).toBeVisible();
	await expectNoHireOrAdd(page);

	// A team's page.
	await openAsMember(page, '/teams/eng');
	await expect(page.getByRole('heading', { name: 'Engineering', exact: true })).toBeVisible();
	await expectNoHireOrAdd(page);

	// The org chart.
	await openAsMember(page, '/teams/org-chart');
	await expect(page.getByRole('heading', { name: /^Org chart/, level: 2 })).toBeVisible();
	await expectNoHireOrAdd(page);

	// Settings › Agent setup.
	await openAsMember(page, '/settings/agents');
	await expect(page.getByRole('main')).toBeVisible();
	await expectNoHireOrAdd(page);

	// The New menu offers no Hire or Add a person (other creation flows stay).
	await openAsMember(page, '/home');
	await page.getByRole('button', { name: 'New', exact: true }).first().click();
	await expect(page.getByRole('menu')).toBeVisible();
	await expect(page.getByRole('menuitem', { name: /^Hire an agent/ })).toHaveCount(0);
	await expect(page.getByRole('menuitem', { name: /^Add a person/ })).toHaveCount(0);
	await page.keyboard.press('Escape');
	await expect(page.getByRole('menu')).toHaveCount(0);

	// Ctrl+K: typing "hire" offers no Hire or Add a person command.
	await page.keyboard.press('ControlOrMeta+k');
	const palette = page.getByRole('dialog', { name: 'Command palette' });
	const input = palette.getByRole('combobox');
	await expect(input).toBeFocused();
	await input.fill('hire');
	await expect(input).toHaveValue('hire');
	await expect(palette.getByRole('option', { name: /hire|add a person/i })).toHaveCount(0);
	await page.keyboard.press('Escape');
	await expect(palette).toBeHidden();

	expect(pageErrors).toEqual([]);
});
