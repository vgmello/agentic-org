import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { enterMockedOrganization } from './mock-organization';

const axeMain = async (page: Page) =>
	(
		await new AxeBuilder({ page })
			.include('[data-testid="local-domain-panel"]')
			.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
			.analyze()
	).violations;

const axeDialog = async (page: Page) =>
	(
		await new AxeBuilder({ page })
			.include('[data-testid="disable-domain-dialog"]')
			.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
			.analyze()
	).violations;

async function noHorizontalOverflow(page: Page) {
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
}

test.beforeEach(async ({ page }) => {
	await enterMockedOrganization(page);
});

test(
	'Settings -> Domains navigation, enable/disable lifecycle, details, and accessibility',
	{ tag: '@webkit' },
	async ({ page }) => {
		await visit(page, '/settings/security');
		const domainsLink = page
			.getByRole('navigation', { name: 'Organization settings' })
			.getByRole('link', { name: 'Domains', exact: true });
		await expect(domainsLink).toBeVisible();
		await domainsLink.click();

		await expect(page).toHaveURL(/\/settings\/domains$/);
		await expect(page).toHaveTitle('Domains · Organization settings · Agentic Org');
		await expect(domainsLink).toHaveAttribute('aria-current', 'page');
		await expect(page.getByRole('heading', { level: 2, name: 'Domains' })).toBeVisible();

		// Default mock scenario is router ready (State B).
		await expect(page.getByTestId('local-domain-ready')).toBeVisible();
		await expect(page.getByTestId('router-health-card')).toContainText('Router ready');
		expect(await axeMain(page)).toEqual([]);
		await noHorizontalOverflow(page);

		// Enable local domain -> transitions to State C (Active) without losing keyboard focus to body.
		await page.getByTestId('enable-local-domain').click();
		await expect(page.getByTestId('local-domain-enabled')).toBeVisible();
		expect(await page.evaluate(() => document.activeElement?.tagName)).not.toBe('BODY');
		await expect(page.getByTestId('local-domain-origin-copy-value')).toHaveText(
			'https://app.agentic-org.internal'
		);
		await expect(page.getByTestId('open-local-domain')).toHaveAttribute(
			'href',
			'https://app.agentic-org.internal'
		);
		await expect(page.getByTestId('open-hq-switcher')).toHaveAttribute(
			'href',
			'https://agentic-org.internal/__hqs'
		);

		// Expand Technical details and verify loopback IP + fingerprints render cleanly.
		await page.getByText('Technical details').click();
		await expect(page.getByTestId('router-health-card')).toContainText('127.0.0.2');
		await expect(page.getByTestId('router-health-card')).toContainText('15353');
		expect(await axeMain(page)).toEqual([]);

		// Disable local domain through confirmation dialog -> returns to State B (Router ready).
		const disableButton = page.getByTestId('disable-local-domain');
		await disableButton.click();
		const dialog = page.getByTestId('disable-domain-dialog');
		await expect(dialog).toBeVisible();
		await expect(dialog).toContainText('without restarting HQ');
		expect(await axeDialog(page)).toEqual([]);
		await page.getByTestId('confirm-disable-domain').click();
		await expect(dialog).toHaveCount(0);
		await expect(page.getByTestId('local-domain-ready')).toBeVisible();
		expect(await page.evaluate(() => document.activeElement?.tagName)).not.toBe('BODY');
	}
);

test('Settings -> Domains handles uninstalled router, non-admin, error, reduced motion, and light report theme', async ({
	page
}) => {
	// State A: router not installed shows one-time setup CLI command, copy control, and diagnostics.
	await visit(page, '/settings/domains?localDomain=uninstalled');
	await expect(page.getByTestId('local-domain-not-installed')).toBeVisible();
	await expect(page.getByTestId('local-domain-setup-command-value')).toHaveText(
		'agentic-org domain enable'
	);
	await expect(page.getByTestId('router-health-card')).toContainText('Setup required');
	await expect(page.getByTestId('local-domain-issues')).toContainText(
		'Shared machine local ingress router is not installed yet.'
	);
	expect(await axeMain(page)).toEqual([]);

	// Verify second real theme (light `report`) + reduced motion keeps clean contrast and zero overflow.
	await page.emulateMedia({ colorScheme: 'light', reducedMotion: 'reduce' });
	await visit(page, '/settings/domains?localDomain=uninstalled&theme=report');
	await expect(page.locator('html')).toHaveAttribute('data-ui-theme', 'report');
	await expect(page.getByTestId('local-domain-not-installed')).toBeVisible();
	expect(await axeMain(page)).toEqual([]);
	await noHorizontalOverflow(page);

	// Non-admin receives domain-specific copy without leaking HTTPS wording.
	await visit(page, '/settings/domains?localDomain=non_admin');
	const nonAdmin = page.getByTestId('local-domain-non-admin');
	await expect(nonAdmin).toBeVisible();
	await expect(nonAdmin).toContainText('local domain settings');
	await expect(nonAdmin).not.toContainText('configure HTTPS');
	expect(await axeMain(page)).toEqual([]);

	// Error state keeps Retry accessible.
	await visit(page, '/settings/domains?localDomain=error');
	await expect(page.getByRole('alert')).toContainText("Couldn't load local domain status");
	await expect(page.getByRole('button', { name: 'Retry' })).toBeVisible();
	expect(await axeMain(page)).toEqual([]);

	// Disable failure announces error inside the open confirmation modal.
	await visit(page, '/settings/domains?localDomain=disable_error');
	await page.getByTestId('disable-local-domain').click();
	const disableDialog = page.getByTestId('disable-domain-dialog');
	await expect(disableDialog).toBeVisible();
	await page.getByTestId('confirm-disable-domain').click();
	await expect(page.getByTestId('disable-domain-error')).toBeVisible();
	await expect(page.getByTestId('disable-domain-error')).toContainText('could not be changed');
	expect(await axeDialog(page)).toEqual([]);
});
