// Organization settings › Agent setup › Connections and Runtimes (T-A328 P4 + T-A785): reachable through the Agent
// setup sub-navigation, with the breadcrumb trail; Add connection opens the wizard for the owner only; Runtimes shows
// model profiles and detected local CLI runtimes with independent error handling and WCAG 2.1 AA contrast across themes.
import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { serveAgentSetupReads, type ServeAgentSetupReadsOptions } from './fakes/agent-setup-reads';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { shot } from './shot';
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

test('Agent setup Connections: wizard labels Connection slug, warns immediately on secret paste, blocks Next, and passes WCAG 2.1 AA in Ocean and Report themes', async ({
	page
}) => {
	const postBodies: string[] = [];
	page.on('request', (req) => {
		if (req.method() === 'POST' && req.url().includes('/provider-connections')) {
			postBodies.push(req.postData() ?? '');
		}
	});
	const errors = await open(page, '/settings/agents/connections');
	await page.emulateMedia({ reducedMotion: 'reduce' });

	await page.getByRole('button', { name: 'Add connection' }).click();
	const dialog = page.getByRole('dialog');
	await expect(dialog).toBeVisible();
	await dialog.getByLabel('Provider').selectOption('claude');
	await dialog.getByRole('button', { name: 'Next' }).click();

	const slugInput = dialog.getByLabel('Connection slug');
	await expect(slugInput).toBeVisible();
	await expect(slugInput).toHaveAttribute('placeholder', 'e.g. claude-api');
	await expect(
		dialog.getByText(
			'A short lowercase identifier (e.g. claude-api), unique in this organization — not an API key.'
		)
	).toBeVisible();

	await dialog.getByLabel('Display name').fill('Claude API');
	await dialog.getByLabel('Subscription identity').fill('team@example.com');
	await slugInput.fill('sk-test-dummy-not-a-real-key');

	// Immediate inline alert appears before clicking Next, with zero network calls.
	const alert = dialog.getByRole('alert');
	await expect(alert).toBeVisible();
	await expect(alert).toContainText(
		'This looks like an API key or secret. Do not paste credentials here'
	);
	await expect(slugInput).toHaveAttribute('aria-invalid', 'true');

	// Clicking Next is blocked on the Details step.
	await dialog.getByRole('button', { name: 'Next' }).click();
	await expect(dialog).toContainText('Step 2 of 3: Details.');
	await expect(alert).toBeVisible();
	expect(postBodies).toEqual([]);

	// WCAG 2.1 AA in Ocean (dark) theme while warning is visible.
	await expect(page.locator('html')).toHaveAttribute('data-ui-theme', 'ocean');
	await shot(page, 'connection-slug-secret-warning-ocean', { context: dialog });
	const oceanAxe = await new AxeBuilder({ page })
		.include('[role="dialog"]')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(oceanAxe.violations).toEqual([]);

	// Replacing with a valid slug clears the alert and advances to Review showing Connection slug.
	await slugInput.fill('claude-api');
	await expect(alert).toHaveCount(0);
	await dialog.getByRole('button', { name: 'Next' }).click();
	await expect(dialog).toContainText('Step 3 of 3: Review.');
	await expect(dialog.locator('dt', { hasText: 'Connection slug' })).toBeVisible();
	await expect(dialog.locator('dd', { hasText: 'claude-api' })).toBeVisible();
	await expect(dialog.locator('dt', { hasText: /^Key$/ })).toHaveCount(0);

	// WCAG 2.1 AA in Report (light) theme while warning is visible.
	await visit(page, '/settings/agents/connections?theme=report');
	await expect(page.locator('html')).toHaveAttribute('data-ui-theme', 'report');
	await page.getByRole('button', { name: 'Add connection' }).click();
	await expect(dialog).toBeVisible();
	await dialog.getByLabel('Provider').selectOption('claude');
	await dialog.getByRole('button', { name: 'Next' }).click();
	await dialog.getByLabel('Connection slug').fill('sk-test-dummy-not-a-real-key');
	await expect(dialog.getByRole('alert')).toBeVisible();
	await shot(page, 'connection-slug-secret-warning-report', { context: dialog });
	const reportAxe = await new AxeBuilder({ page })
		.include('[role="dialog"]')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(reportAxe.violations).toEqual([]);
	expect(postBodies).toEqual([]);
	expect(errors).toEqual([]);
});
