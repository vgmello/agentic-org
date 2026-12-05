import { expect, test, type Page } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { shot } from './shot';

async function openChat(page: Page, url = '/chat') {
	await enterMockedOrganization(page);
	await expect(page).toHaveURL(/\/teams\/members$/);
	await visit(page, url);
	await expect(page.getByTestId('conversation-title')).toBeVisible();
}

test('T-A773: unified Find+compose rail, hyphenated channel nesting, and # channel create polish', async ({
	page
}) => {
	await page.setViewportSize({ width: 1280, height: 900 });
	await openChat(page);

	const nav = page.getByRole('navigation', { name: 'Chat', exact: true });
	const find = nav.getByTestId('chat-find');
	await expect(find).toHaveAttribute('placeholder', 'Find');

	// Compose icon lives inside the right end of Find; Channels '+' trigger opens Add a channel.
	const composeBtn = nav.getByTestId('chat-new-message');
	await expect(composeBtn).toHaveAttribute('aria-label', 'New message');
	const [findBox, composeBox] = await Promise.all([find.boundingBox(), composeBtn.boundingBox()]);
	expect(findBox).not.toBeNull();
	expect(composeBox).not.toBeNull();
	expect(composeBox!.x).toBeGreaterThan(findBox!.x + findBox!.width / 2);
	expect(composeBox!.x + composeBox!.width).toBeLessThanOrEqual(findBox!.x + findBox!.width + 1);

	// Omit !is_member A2A DMs from main rail and Find.
	await expect(nav.getByTestId('as-owner')).toHaveCount(0);
	await find.fill('Noor Haddad');
	await expect(nav.locator('[data-conversation="c-dm-sam-noor"]')).toHaveCount(0);
	await find.press('Escape');
	await expect(find).toHaveValue('');

	// Create a hyphenated child channel (#release-v1-tech) via Channels '+' trigger.
	await nav.getByTestId('chat-add-channel').click();
	const dialog = page.getByRole('dialog', { name: 'Add a channel', exact: true });
	await expect(dialog).toBeVisible();
	await dialog.getByLabel('Name').fill('Release v1 tech');
	await expect(dialog).toContainText('It will be #release-v1-tech.');
	await dialog.getByRole('button', { name: 'Add channel', exact: true }).click();
	await expect(dialog).toBeHidden();
	await expect(page.getByTestId('conversation-title')).toHaveText('#release-v1-tech');

	// Verify #release-v1-tech nests one level under #release-v1 showing suffix 'tech'.
	const kidsList = nav.locator('[data-testid="channel-kids"][data-parent-channel="c-release-v1"]');
	await expect(kidsList).toBeVisible();
	await expect(kidsList.getByTestId('conversation-link')).toHaveText('tech');

	// Switch to #general so we can collapse and re-expand #release-v1 cleanly.
	await nav.locator('[data-conversation="c-general"]').click();
	const fold = nav.locator('[data-testid="channel-fold"][data-channel-parent="c-release-v1"]');
	await expect(fold).toHaveAttribute('aria-expanded', 'true');
	await fold.click();
	await expect(fold).toHaveAttribute('aria-expanded', 'false');
	await expect(kidsList).toHaveCount(0);
	await fold.click();
	await expect(fold).toHaveAttribute('aria-expanded', 'true');
	await expect(kidsList).toBeVisible();

	await shot(page, 't-a773-rail-dark-nested');

	// Switch to light theme (report) and capture light visual evidence.
	await page.evaluate(() => {
		document.documentElement.setAttribute('data-ui-theme', 'report');
		document.documentElement.classList.remove('dark');
	});
	await shot(page, 't-a773-rail-light-nested');
});

test(
	'T-A773: / shortcut focuses conversation search in channels/DMs and Find in Threads/Mentions without hijacking inputs',
	{ tag: '@webkit' },
	async ({ page }) => {
		await page.setViewportSize({ width: 1280, height: 900 });
		await openChat(page, '/chat?c=c-general');

		// In a channel, '/' focuses conversation search (not command palette).
		await page.getByTestId('conversation-title').click();
		await page.keyboard.press('/');
		await expect(page.getByTestId('chat-search')).toBeFocused();
		await expect(page.getByRole('dialog', { name: /Command/i })).toHaveCount(0);

		// Typing '/' inside the composer must NOT hijack focus.
		const composer = page.getByTestId('composer');
		await composer.click();
		await composer.type('/');
		await expect(composer).toBeFocused();
		await expect(composer).toHaveValue('/');

		// In Mentions view, '/' focuses the Chat rail Find input.
		const nav = page.getByRole('navigation', { name: 'Chat', exact: true });
		await nav.getByTestId('mentions-link').click();
		await expect(page.getByTestId('conversation-title')).toHaveText('Mentions');
		await page.getByTestId('conversation-title').click();
		await page.keyboard.press('/');
		await expect(nav.getByTestId('chat-find')).toBeFocused();

		// In Threads view, '/' also focuses the Chat rail Find input.
		await nav.getByTestId('threads-link').click();
		await expect(page.getByTestId('conversation-title')).toHaveText('Threads');
		await page.getByTestId('conversation-title').click();
		await page.keyboard.press('/');
		await expect(nav.getByTestId('chat-find')).toBeFocused();
	}
);

test('T-A773: Close DM via row x and header menu, Undo toast, localStorage persistence, and direct A2A URL', async ({
	page
}) => {
	await page.setViewportSize({ width: 1280, height: 900 });
	await openChat(page, '/chat?c=c-general');

	const nav = page.getByRole('navigation', { name: 'Chat', exact: true });
	const samRow = nav.locator('[data-conversation="c-dm-sam"]');
	await expect(samRow).toBeVisible();

	// Close Sam's DM from the sidebar row 'x' control and undo via toast.
	await samRow.hover();
	await nav.locator('[data-conversation-close="c-dm-sam"]').click();
	await expect(nav.locator('[data-conversation="c-dm-sam"]')).toHaveCount(0);
	const undoBtn = page.getByRole('button', { name: 'Undo', exact: true });
	await expect(undoBtn).toBeVisible();
	await undoBtn.click();
	await expect(nav.locator('[data-conversation="c-dm-sam"]')).toBeVisible();

	// Open Sam's DM and close it via the DM header '...' menu -> falls back to #general & persists across reload.
	await nav.locator('[data-conversation="c-dm-sam"]').click();
	await expect(page.getByTestId('conversation-title')).toHaveText('Sam Okafor');
	await page.getByTestId('dm-header-menu').click();
	await page.getByTestId('dm-header-close').click();
	await expect(page.getByTestId('conversation-title')).toHaveText('#general');
	await expect(nav.locator('[data-conversation="c-dm-sam"]')).toHaveCount(0);

	// Reload keeps Sam's DM hidden via localStorage.
	await visit(page, '/chat?c=c-general');
	await expect(nav.locator('[data-conversation="c-dm-sam"]')).toHaveCount(0);

	// Finding Sam in Find lets the user jump back in and reopen the DM.
	const find = nav.getByTestId('chat-find');
	await find.fill('Sam');
	await nav.locator('[data-conversation="c-dm-sam"]').click();
	await expect(page.getByTestId('conversation-title')).toHaveText('Sam Okafor');
	await expect(nav.locator('[data-conversation="c-dm-sam"]')).toBeVisible();

	// Direct URL to !is_member A2A DM still opens read-only while staying off the main rail.
	await visit(page, '/chat?c=c-dm-sam-noor');
	await expect(page.getByTestId('reading-as-owner')).toBeVisible();
	await expect(nav.getByTestId('as-owner')).toHaveCount(0);
});
