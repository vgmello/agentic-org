import { expect, test } from '@playwright/test';
import { quiet } from './collector';
import { shot } from '../e2e/shot';
import { signInAsAdmin } from '../e2e/web-session';

const policy =
	"default-src 'none'; script-src 'report-sample' 'self' {script_hashes}; style-src 'self' 'unsafe-inline'; img-src 'self' blob:; font-src 'self'; connect-src 'self'; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; object-src 'none'; report-uri /__csp-report";
const routes: ReadonlyArray<readonly [string, RegExp]> = [
	['/', /\/(welcome|home|teams)$/],
	['/welcome', /\/welcome$/],
	['/create', /\/create$/],
	['/agents', /\/teams\/members$/],
	['/org-chart', /\/teams\/org-chart$/],
	['/projects', /\/projects$/],
	['/projects/atlas', /\/projects\/atlas(\/work)?$/],
	['/work', /\/work$/],
	['/chat', /\/chat$/],
	['/processes', /\/settings\/processes$/],
	['/offices', /\/settings\/offices$/],
	['/sessions', /\/activity$/],
	['/activity', /\/activity$/],
	['/settings', /\/settings(\/general)?$/]
];

test('B1-05 Part B: identical CSP permits every route, a dialog, a sheet and a toast', async ({
	page
}) => {
	test.setTimeout(120_000);
	// The session pages are enabled (A3): sign in first, as the mocked suite does; signed in, the instance URL opens /welcome.
	await signInAsAdmin(page);
	await page.goto('/create');
	await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
	await page.getByLabel('Name').fill('CSP Smoke');
	await page.getByLabel('Org Git URL').fill('https://example.com/csp/smoke.git');
	await page.getByLabel('State branch').fill('main');
	await page.getByRole('button', { name: 'Create organization' }).click();
	await expect(page.getByRole('heading', { name: /Created CSP Smoke/ })).toBeVisible();
	await page.getByRole('button', { name: 'Open CSP Smoke' }).click();
	await expect(page).toHaveURL(/\/(home|teams\/members|welcome)$/);
	// Seed the mocked office connection directly on the current origin (avoid navigating to /favicon.svg).
	await page.evaluate(() => {
		const id = 'org-csp-smoke';
		const office = {
			id: `office-${id}`,
			organization_id: id,
			name: 'HQ',
			role: 'hq',
			host: 'This computer',
			status: 'active'
		};
		const org = { id, name: 'CSP Smoke', created_at: new Date().toISOString(), offices: [office] };
		localStorage.setItem('agentic-org.mock.organizations', JSON.stringify([org]));
		localStorage.setItem(
			'agentic-org.mock.connections',
			JSON.stringify([{ office, organization: org }])
		);
	});
	for (const [path, expectedUrl] of routes)
		await test.step(`fresh route ${path}`, async () => {
			const response = await page.goto(path);
			expect(response?.status()).toBe(200);
			const header = response!.headers()['content-security-policy'] ?? '';
			const hashes = header.match(/'sha256-[A-Za-z0-9+/]{43}='/g) ?? [];
			expect(hashes.length).toBeGreaterThan(0);
			expect(header.replace(hashes.join(' '), '{script_hashes}')).toBe(policy);
			await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
			await expect(page).toHaveURL(expectedUrl);
		});

	await page.goto('/settings/offices');
	const office = page.getByTestId('office-row').first().getByRole('button');
	await office.press('Enter');
	await expect(page.getByTestId('office-details')).toBeVisible();
	await expect(page.getByTestId('office-details')).toContainText('Online');
	await shot(page, 'csp-office-sheet', { context: page.getByTestId('office-details') });
	await page.keyboard.press('Escape');
	await expect(office).toBeFocused();
	await page.goto('/projects/atlas/work');
	await page.getByRole('tab', { name: /^Bugs/ }).click();
	await page.getByRole('button', { name: 'Report bug', exact: true }).press('Enter');
	const dialog = page.getByRole('dialog', { name: /^Report a bug/ });
	await expect(dialog).toBeVisible();
	await dialog.getByLabel('Title').fill('CSP smoke');
	await dialog.getByLabel('What happened').fill('A test report under the production policy.');
	await dialog.getByRole('radio', { name: /^Minor/ }).check();
	await shot(page, 'csp-report-dialog', { context: dialog });
	await dialog.getByRole('button', { name: 'Report bug' }).click();
	await expect(dialog).toBeHidden();
	await expect(page.getByText(/Bug [A-Z0-9-]+ saved\./)).toBeVisible();
	await shot(page, 'csp-reported-toast');
	await quiet(); // WebKit can drop reports sent while a context is closing.
});
