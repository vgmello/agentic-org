import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { shot } from './shot';

async function openChat(page: Page, query = '') {
	await enterMockedOrganization(page);
	await expect(page).toHaveURL(/\/teams\/members$/);
	await visit(page, `/chat${query}`);
	await expect(page.getByTestId('conversation-title')).toBeVisible();
}

async function setTheme(page: Page, theme: 'ocean' | 'report') {
	await page.evaluate(async (next) => {
		document.documentElement.setAttribute('data-ui-theme', next);
		document.documentElement.classList.toggle('light', next === 'report');
		document.documentElement.classList.toggle('dark', next !== 'report');
		await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
		for (const anim of document.getAnimations()) anim.finish();
	}, theme);
}

test('T-A772: one-line channel header (Title | description), ghost actions, Files panel, and toggled search', async ({
	page
}) => {
	await page.setViewportSize({ width: 1280, height: 800 });
	await openChat(page, '?c=c-project-atlas');

	await expect(page.getByTestId('conversation-title')).toHaveText('#atlas');
	await expect(page.getByTestId('channel-project-link')).toHaveText('Atlas');
	await expect(page.getByTestId('channel-project-link')).toHaveAttribute('href', '/projects/atlas');
	await expect(page.getByTestId('members-button')).toContainText(/\d+ members?/);
	await expect(page.getByTestId('files-button')).toBeVisible();
	await expect(page.getByTestId('chat-details-toggle')).toBeHidden();
	await expect(page.getByTestId('chat-search-row')).toHaveCount(0);

	// Channel with description shows Title | description on one line.
	await visit(page, '/chat?c=c-release-v1');
	await expect(page.getByTestId('conversation-title')).toHaveText('#release-v1');
	await expect(page.getByTestId('conversation-description')).toHaveText(
		'Shipping v1: dates, blockers and the go/no-go.'
	);
	await shot(page, 't-a772-channel-header-dark');

	await setTheme(page, 'report');
	await shot(page, 't-a772-channel-header-light');
	await setTheme(page, 'ocean');

	// Files ghost button opens Files panel; Escape closes and restores focus.
	const filesBtn = page.getByTestId('files-button');
	await filesBtn.click();
	await expect(page.getByTestId('files-panel')).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(page.getByTestId('files-panel')).toBeHidden();
	await expect(filesBtn).toBeFocused();

	// Search icon toggles in-conversation search row; Escape closes and restores focus.
	const searchToggle = page.getByTestId('chat-search-toggle');
	await searchToggle.click();
	const searchInput = page.getByTestId('chat-search');
	await expect(searchInput).toBeFocused();
	await page.keyboard.press('Escape');
	await expect(page.getByTestId('chat-search-row')).toHaveCount(0);
	await expect(searchToggle).toBeFocused();

	// Pressing '/' opens and focuses search cleanly.
	await page.keyboard.press('/');
	await expect(searchInput).toBeFocused();
	await page.keyboard.press('Escape');
	await expect(page.getByTestId('chat-search-row')).toHaveCount(0);
});

test('T-A772: DM header shows agent sparkle badge, Role · Agent subtitle, and pending requests indicator', async ({
	page
}) => {
	await page.setViewportSize({ width: 1280, height: 800 });
	await enterMockedOrganization(page);
	await expect(page).toHaveURL(/\/teams\/members$/);

	// Seed a pending ask inside Sam's DM plus an additional open request from Sam in Inbox.
	await page.evaluate(async () => {
		const { chatApi } = await import('/e2e/fakes/modules/messaging.ts');
		const origSnapshot = chatApi.snapshot.bind(chatApi);
		chatApi.snapshot = async (...args: Parameters<typeof origSnapshot>) => {
			const snap = await origSnapshot(...args);
			const owner =
				snap.state.conversations.find((c) => c.id === 'c-dm-sam')?.members[0] ?? 'owner';
			if (!snap.state.messages.some((m) => m.id === 'm-dm-sam-ask')) {
				snap.state.messages = [
					...snap.state.messages,
					{
						id: 'm-dm-sam-ask',
						conversation_id: 'c-dm-sam',
						from: 'sam',
						kind: 'request',
						body: 'Confirm rollout window for office sync?',
						addressed_to: owner,
						options: [
							{ id: 'now', label: 'Ship today' },
							{ id: 'tomorrow', label: 'Wait until tomorrow' }
						],
						created_at: new Date().toISOString()
					},
					{
						id: 'm-other-sam-ask',
						conversation_id: 'c-general',
						from: 'sam',
						kind: 'request',
						body: 'Approve build host rotation?',
						addressed_to: owner,
						created_at: new Date().toISOString()
					}
				];
			}
			return snap;
		};
	});

	await page
		.getByRole('navigation', { name: 'Main', exact: true })
		.getByRole('link', { name: 'Chat', exact: true })
		.click();
	await page
		.getByRole('navigation', { name: 'Chat', exact: true })
		.locator('[data-conversation="c-dm-sam"]')
		.click();

	await expect(page.getByTestId('conversation-title')).toHaveText('Sam Okafor');
	await expect(page.getByTestId('dm-agent-sparkle')).toBeVisible();
	await expect(page.getByTestId('conversation-description')).toContainText('Agent');
	await expect(page.getByTestId('dm-requests-indicator')).toBeVisible();
	await expect(page.getByTestId('dm-requests-here')).toContainText('1 request here');
	await expect(page.getByTestId('dm-requests-inbox')).toContainText('more in Inbox');
	await shot(page, 't-a772-dm-header-dark');

	await setTheme(page, 'report');
	await shot(page, 't-a772-dm-header-light');
	await setTheme(page, 'ocean');

	// Clicking '1 request here' jumps to and highlights the active ask card.
	await page.getByTestId('dm-requests-here').click();
	await expect(page.locator('[data-id="m-dm-sam-ask"]')).toBeVisible();

	// Person DM has no agent sparkle badge.
	await page
		.getByRole('navigation', { name: 'Chat', exact: true })
		.locator('[data-conversation="c-dm-avery"]')
		.click();
	await expect(page.getByTestId('conversation-title')).toHaveText('Avery Stone');
	await expect(page.getByTestId('dm-agent-sparkle')).toHaveCount(0);
});

test(
	'T-A772: <1000px Details toggle + <dl> drawer works cleanly with zero overflow, 200% text, reduced motion, and axe AA',
	{ tag: '@webkit' },
	async ({ page }) => {
		await page.emulateMedia({ reducedMotion: 'reduce' });
		await page.setViewportSize({ width: 900, height: 760 });
		await openChat(page, '?c=c-project-atlas');

		await expect(page.getByTestId('channel-project-link')).toBeHidden();
		await expect(page.getByTestId('members-button')).toBeHidden();
		const detailsToggle = page.getByTestId('chat-details-toggle');
		await expect(detailsToggle).toBeVisible();
		await detailsToggle.click();

		const drawer = page.getByTestId('conversation-details');
		await expect(drawer).toBeVisible();
		await expect(drawer.getByTestId('details-project-link')).toHaveText('Atlas');
		await expect(drawer.getByTestId('details-members-button')).toContainText(/\d+ members?/);
		await shot(page, 't-a772-details-900-dark');

		// Axe accessibility check on header + Details drawer in dark theme.
		const darkAxe = await new AxeBuilder({ page })
			.include('.chat-conv-head')
			.withTags(['wcag2a', 'wcag2aa', 'wcag21aa'])
			.analyze();
		expect(darkAxe.violations).toEqual([]);

		// Switch to light theme, screenshot, and run axe check.
		await setTheme(page, 'report');
		await shot(page, 't-a772-details-900-light');
		const lightAxe = await new AxeBuilder({ page })
			.include('.chat-conv-head')
			.withTags(['wcag2a', 'wcag2aa', 'wcag21aa'])
			.analyze();
		expect(lightAxe.violations).toEqual([]);

		// Escape closes Details drawer and restores focus to Details toggle.
		await page.keyboard.press('Escape');
		await expect(drawer).toBeHidden();
		await expect(detailsToggle).toBeFocused();

		// 320px narrow viewport at 200% text scale with Details open must not overflow horizontally.
		await setTheme(page, 'ocean');
		await page.setViewportSize({ width: 320, height: 700 });
		await page.evaluate(() => {
			document.documentElement.style.setProperty('font-size', '200%', 'important');
		});
		await detailsToggle.click();
		await expect(drawer).toBeVisible();
		const overflow = await page.evaluate(
			() => document.documentElement.scrollWidth - window.innerWidth
		);
		expect(overflow).toBeLessThanOrEqual(1);
		await shot(page, 't-a772-details-320-200pct');
	}
);
