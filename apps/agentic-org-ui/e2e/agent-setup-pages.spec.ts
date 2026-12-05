// Organization settings › Agent setup › Connections and Runtimes (T-A328 P4 + T-A785): reachable through the Agent
// setup sub-navigation, with the breadcrumb trail; Add connection opens the wizard for the owner only; Runtimes shows
// model profiles and detected local CLI runtimes with independent error handling and WCAG 2.1 AA contrast across themes.
import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { serveAgentSetupReads, type ServeAgentSetupReadsOptions } from './fakes/agent-setup-reads';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { signInAsAdmin } from './web-session';

async function open(page: Page, path = '/settings/agents', options?: ServeAgentSetupReadsOptions) {
	const errors: string[] = [];
	page.on('pageerror', (error) => errors.push(error.message));
	await serveAgentSetupReads(page, options);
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
	await expect(page.getByRole('heading', { name: 'Detected CLI runtimes' })).toBeVisible();
	await expect(page.locator('li[data-cli-runtime="claude"]')).toContainText(
		'/usr/local/bin/claude'
	);
	await expect(
		page.locator('li[data-cli-runtime="claude"] [data-cli-status="installed"]')
	).toContainText('Installed');
	await expect(
		page.locator('li[data-cli-runtime="gemini"] [data-cli-status="not_installed"]')
	).toContainText('Not installed');
	await expect(page.locator('li[data-cli-runtime="gemini"] [data-binary-path]')).toHaveCount(0);
	expect(errors).toEqual([]);
});

test('Agent setup Runtimes: CLI runtime error does not block model profiles, Retry recovers cleanly, and WCAG 2.1 AA passes in Ocean and Report themes', async ({
	page
}) => {
	let failCli = true;
	const errors = await open(page, '/settings/agents/runtimes', {
		cliRuntimes: () =>
			failCli
				? { status: 503, json: { error: { code: 'unavailable', message: 'Office offline.' } } }
				: {
						status: 200,
						json: {
							result: {
								office_id: 'office-hq',
								runtimes: [
									{
										runtime_id: 'claude',
										display_name: 'Claude Code',
										binary_name: 'claude',
										protocol: 'stream_json',
										provider_type: 'anthropic',
										installed: true,
										binary_path: '/usr/local/bin/claude'
									},
									{
										runtime_id: 'gemini',
										display_name: 'Gemini CLI',
										binary_name: 'gemini',
										protocol: 'acp',
										provider_type: 'google',
										installed: false
									}
								]
							}
						}
					}
	});

	// Model profiles remain visible while detected CLI runtimes show independent error + Retry.
	await expect(page.getByRole('heading', { name: 'Standard' })).toBeVisible();
	const section = page.locator('[data-detected-cli-runtimes]');
	await expect(section.getByRole('alert')).toContainText('Office offline. (code: unavailable)');

	failCli = false;
	const retryBtn = section.getByRole('button', { name: 'Retry' });
	await retryBtn.focus();
	await page.keyboard.press('Enter');
	await expect(section.locator('li[data-cli-runtime="claude"]')).toBeVisible();
	await expect(section.locator('li[data-cli-runtime="gemini"]')).toBeVisible();
	// Focus moves to the section heading rather than falling to <body>.
	await expect(page.locator('#detected-cli-runtimes-heading')).toBeFocused();

	// WCAG 2.1 AA in dark Ocean theme + reduced motion.
	await page.emulateMedia({ reducedMotion: 'reduce' });
	await expect(page.locator('html')).toHaveAttribute('data-ui-theme', 'ocean');
	const oceanAxe = await new AxeBuilder({ page })
		.include('main')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(oceanAxe.violations).toEqual([]);

	// WCAG 2.1 AA in light Report theme.
	await visit(page, '/settings/agents/runtimes?theme=report');
	await expect(page.locator('html')).toHaveAttribute('data-ui-theme', 'report');
	await expect(page.locator('li[data-cli-runtime="claude"]')).toBeVisible();
	const reportAxe = await new AxeBuilder({ page })
		.include('main')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(reportAxe.violations).toEqual([]);
	expect(errors).toEqual([]);
});

test('Agent setup Connections: a plain member sees no Add connection', async ({ page }) => {
	const errors = await open(page, '/settings/agents/connections?mock=as-leo');
	await expect(page.locator('main li[data-connection="conn-claude"]')).toBeVisible();
	await expect(page.getByRole('button', { name: 'Add connection' })).toHaveCount(0);
	expect(errors).toEqual([]);
});
