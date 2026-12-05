import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { shot } from './shot';

const PNG_1X1 = Buffer.from(
	'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO7+X8sAAAAASUVORK5CYII=',
	'base64'
);

async function openChat(page: Page, query = '?c=c-release-v1') {
	await enterMockedOrganization(page);
	await expect(page).toHaveURL(/\/teams\/members$/);
	await visit(page, `/chat${query}`);
	await expect(page.getByTestId('composer')).toBeVisible();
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

test(
	'T-A774: # channel autocomplete (main & thread), clickable #channel link, and @ mention ordering / agents-only after /ask @',
	{ tag: '@webkit' },
	async ({ page }) => {
		await page.setViewportSize({ width: 1280, height: 800 });
		await openChat(page, '?c=c-release-v1');

		const box = page.getByTestId('composer');
		const popup = page.getByTestId('composer-popup');

		// 1. @ mention ordering: @here first, then conversation members before outside members, aria-activedescendant + Arrow/Esc/Enter.
		await box.fill('@');
		await expect(popup).toBeVisible();
		await expect(popup).toHaveAttribute('data-assist-kind', 'mention');
		await expect(box).toHaveAttribute('aria-controls', /^composer-popup-/);
		const initialActive = await box.getAttribute('aria-activedescendant');
		expect(initialActive).toMatch(/^composer-opt-/);
		const options = popup.getByRole('option');
		await expect(options.nth(0)).toContainText('@here');
		await expect(options.nth(1)).toContainText('in this conversation');
		await box.press('ArrowDown');
		const secondActive = await box.getAttribute('aria-activedescendant');
		expect(secondActive).not.toBe(initialActive);
		await shot(page, 't-a774-mention-assist-dark');

		await setTheme(page, 'report');
		await shot(page, 't-a774-mention-assist-light');
		await setTheme(page, 'ocean');

		// Axe WCAG 2.1 AA check with assist listbox open.
		const axe = await new AxeBuilder({ page })
			.include('.chat-compose')
			.withTags(['wcag2a', 'wcag2aa', 'wcag21aa'])
			.analyze();
		expect(axe.violations).toEqual([]);

		await box.press('Escape');
		await expect(popup).toHaveCount(0);
		await expect(box).not.toHaveAttribute('aria-controls');

		// 2. Agents-only after `/ask @` (no @here, no person Avery Stone).
		await box.fill('/ask @');
		await expect(popup).toBeVisible();
		await expect(popup).not.toContainText('@here');
		await expect(popup).not.toContainText('Avery Stone');
		await expect(popup).toContainText('Sam Okafor');

		// 3. `#` channel autocomplete in main composer + clickable `#channel` link navigating to channel.
		await box.fill('Follow up in #at');
		await expect(popup).toBeVisible();
		await expect(popup).toHaveAttribute('data-assist-kind', 'channel');
		await expect(popup).toContainText('#atlas');
		await box.press('Tab');
		await expect(box).toHaveValue('Follow up in #atlas ');
		await box.press('Enter');

		const sent = page.getByTestId('message').filter({ hasText: 'Follow up in' });
		const chanLink = sent.getByTestId('channel-link').filter({ hasText: '#atlas' });
		await expect(chanLink).toBeVisible();
		await chanLink.click();
		await expect(page.getByTestId('conversation-title')).toHaveText('#atlas');

		// 4. `#` channel autocomplete also works in thread composer (while `/` commands stay off in thread).
		await visit(page, '/chat?c=c-release-v1');
		await page.getByTestId('replies-link').first().click();
		const thread = page.getByTestId('thread-panel');
		const threadBox = thread.getByTestId('composer');
		await threadBox.fill('Check #gen');
		const threadPopup = thread.getByTestId('composer-popup');
		await expect(threadPopup).toHaveAttribute('data-assist-kind', 'channel');
		await expect(threadPopup).toContainText('#general');
		await threadBox.press('Enter');
		await expect(threadBox).toHaveValue('Check #general ');
	}
);

test('T-A774: live /task creation and live /ask structured flow (zero Sample data badge)', async ({
	page
}) => {
	await page.setViewportSize({ width: 1280, height: 800 });
	await openChat(page, '?c=c-project-atlas');

	const box = page.getByTestId('composer');
	const popup = page.getByTestId('composer-popup');

	// Slash popup lists /task, /ask, /files.
	await box.fill('/');
	await expect(popup).toHaveAttribute('data-assist-kind', 'slash');
	await expect(popup).toContainText('/task');
	await expect(popup).toContainText('/ask');
	await expect(popup).toContainText('/files');

	// Live /task creates a real work item (no Sample data badge).
	await box.fill('/task @sam Verify composer assists');
	await box.press('Enter');
	const taskDialog = page.getByRole('dialog', { name: 'Assign a task to Sam Okafor' });
	await expect(taskDialog).toBeVisible();
	await expect(taskDialog.getByText('Sample data')).toHaveCount(0);
	await expect(taskDialog.getByLabel('Title')).toHaveValue('Verify composer assists');
	await taskDialog.getByRole('button', { name: 'Create task' }).click();
	await expect(taskDialog).toBeHidden();
	await expect(page.getByText(/Created task T-A\d+: "Verify composer assists"/)).toBeVisible();

	// Live /ask posts a real structured AskCard with choices into the conversation.
	await box.fill('/ask @sam Ship Slice 4 today?');
	await box.press('Enter');
	const askDialog = page.getByRole('dialog', { name: 'Ask Sam Okafor' });
	await expect(askDialog).toBeVisible();
	await expect(askDialog.getByText('Sample data')).toHaveCount(0);
	await askDialog.getByLabel(/Choices/).fill('Ship now\nWait until tomorrow');
	await askDialog.getByRole('button', { name: 'Send ask' }).click();
	await expect(askDialog).toBeHidden();
	await expect(page.getByText('Ask sent to Sam Okafor.')).toBeVisible();
	const askCard = page.getByTestId('ask-card').filter({ hasText: 'Ship Slice 4 today?' });
	await expect(askCard).toBeVisible();
	await expect(askCard).toContainText('Ask: Alex Kim asks Sam Okafor');
	await expect(askCard).toContainText("Waiting for Sam Okafor's answer");

	// Live /files opens the conversation Files panel cleanly (and Escape closes it, returning focus to composer).
	await box.focus();
	await box.fill('/files');
	await box.press('Enter');
	await expect(page.locator('#chat-files-panel')).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(page.locator('#chat-files-panel')).toHaveCount(0);
	await expect(box).toBeFocused();
});

test('T-A774: inline [Image 1]/[File 1] tokens insert at caret, renumber on remove, delete atomically on Backspace, and render interactive ref chips', async ({
	page
}) => {
	await page.emulateMedia({ reducedMotion: 'reduce' });
	await page.setViewportSize({ width: 1280, height: 800 });
	await openChat(page, '?c=c-general');

	const box = page.getByTestId('composer');
	const fileInput = page.locator('.chat-compose input[type="file"]');

	await box.click();
	await box.fill('Compare');
	await fileInput.setInputFiles([
		{ name: 'first.png', mimeType: 'image/png', buffer: PNG_1X1 },
		{ name: 'second.png', mimeType: 'image/png', buffer: PNG_1X1 },
		{ name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('hello world') }
	]);

	await expect(box).toHaveValue('Compare [Image 1] [Image 2] [File 1] ');
	const trayRefs = page.getByTestId('staged-attachment-ref');
	await expect(trayRefs).toHaveText(['Image 1', 'Image 2', 'File 1']);

	// Removing first image removes [Image 1] and renumbers [Image 2] -> [Image 1] while keeping [File 1].
	await page.getByRole('button', { name: 'Remove first.png', exact: true }).click();
	await expect(trayRefs).toHaveText(['Image 1', 'File 1']);
	await expect(box).toHaveValue('Compare [Image 1] [File 1] ');

	// Backspace immediately after [File 1] deletes the whole token atomically, leaving notes.txt staged in tray.
	await box.click();
	await box.evaluate((el: HTMLTextAreaElement) => {
		const idx = el.value.indexOf('[File 1]') + '[File 1]'.length;
		el.setSelectionRange(idx, idx);
	});
	await box.press('Backspace');
	await expect(box).toHaveValue('Compare [Image 1]  ');
	await expect(trayRefs).toHaveText(['Image 1', 'File 1']);

	// Re-add [File 1] reference and send the message so both chips render interactively.
	await box.fill('Compare [Image 1] and [File 1]');
	await expect(page.locator('[data-testid="staged-attachment"][data-status="ready"]')).toHaveCount(
		2
	);
	await box.press('Enter');

	const msg = page.getByTestId('message').filter({ hasText: 'Compare' }).last();
	const imgChip = msg.getByTestId('attachment-ref-chip').filter({ hasText: 'Image 1' });
	const fileChip = msg.getByTestId('attachment-ref-chip').filter({ hasText: 'File 1' });
	await expect(imgChip).toBeVisible();
	await expect(fileChip).toBeVisible();
	await expect(msg.getByTestId('attachment-ref-tag')).toHaveText(['Image 1', 'File 1']);

	// Hovering [Image 1] chip highlights the image tile.
	await imgChip.hover();
	await expect(
		msg.locator('[data-testid="attachment-image-tile"][data-ref="Image 1"]')
	).toHaveClass(/is-ref-hit/);
	await shot(page, 't-a774-ref-chips-dark');

	await setTheme(page, 'report');
	await shot(page, 't-a774-ref-chips-light');
	await setTheme(page, 'ocean');

	// Clicking [Image 1] opens ImageLightbox; Escape closes and returns focus to [Image 1] chip.
	await imgChip.click();
	await expect(page.getByRole('dialog')).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(imgChip).toBeFocused();
});
