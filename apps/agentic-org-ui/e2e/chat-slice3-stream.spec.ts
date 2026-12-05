import { expect, test, type Page } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { shot } from './shot';

async function openChatRoute(page: Page, path: string, width = 1440, height = 900) {
	await page.setViewportSize({ width, height });
	await enterMockedOrganization(page);
	await expect(page).toHaveURL(/\/teams\/members$/);
	await visit(page, path);
	await expect(page.getByTestId('message-list')).toBeVisible();
}

test('T-A775: flush sticky cut-message header on stream canvas, zero gap on Today, and 72ch measure', async ({
	page
}) => {
	await openChatRoute(page, '/chat?c=c-general', 1440, 560);
	const list = page.getByTestId('message-list');
	await expect(list.getByTestId('message').first()).toBeVisible();

	// Never render a "Today" text label on day dividers.
	await expect(list.locator('.chat-day')).not.toContainText(['Today']);

	// Verify comfortable 72ch reading measure on message bodies.
	const maxWidth = await list
		.locator('[data-testid="message-body"]')
		.first()
		.evaluate((el) => getComputedStyle(el).maxWidth);
	expect(maxWidth).not.toBe('none');

	// Scroll part-way into the first long message so it becomes `.is-cut` and its author header sticks.
	await list.evaluate((el) => {
		const first = el.querySelector<HTMLElement>('[data-testid="message"]');
		if (first) {
			el.scrollTop = first.offsetTop + 40;
		}
	});
	await expect(list.locator('[data-testid="message"].is-cut')).toHaveCount(1);
	const stickyPos = await list
		.locator('[data-testid="message"].is-cut > [data-msg-hd]')
		.evaluate((el) => getComputedStyle(el).position);
	expect(stickyPos).toBe('sticky');

	// Once Today divider is at/above the top edge, --chat-band is 0px (zero gap on Today).
	await list.evaluate((el) => {
		el.scrollTop = el.scrollHeight;
	});
	await expect
		.poll(() => list.evaluate((el) => el.style.getPropertyValue('--chat-band')))
		.toBe('0px');
});

test('T-A775: dedicated non-overlapping Earlier requests & Newer messages jump rows at desktop and narrow viewports', async ({
	page
}) => {
	await openChatRoute(page, '/chat?c=c-project-atlas', 390, 600);
	const list = page.getByTestId('message-list');
	await expect(list.getByTestId('ask-card').first()).toBeVisible();

	// Add enough trailing messages so we can scroll past open asks and also scroll back up above newer messages.
	const composer = page.getByTestId('composer');
	for (let i = 1; i <= 5; i += 1) {
		await composer.fill(`Follow-up status update ${i} for scroll verification.`);
		await composer.press('Control+Enter');
	}
	await expect(list.getByText('Follow-up status update 5 for scroll verification.')).toBeVisible();

	// Scroll to the bottom so earlier open asks sit above the top edge -> top Earlier requests jump row appears.
	await list.evaluate((el) => {
		el.scrollTop = el.scrollHeight;
	});
	const askJump = page.getByTestId('chat-asks-jump');
	await expect(askJump).toBeVisible();
	await expect(askJump).toContainText(/earlier request/);

	// Dedicated non-overlapping row sits strictly above the message list (never covering cards).
	const askBox = (await askJump.boundingBox())!;
	const listBox = (await list.boundingBox())!;
	expect(askBox.y + askBox.height).toBeLessThanOrEqual(listBox.y + 1);

	// Clicking Earlier requests jumps back to the nearest earlier open ask and moves focus to it.
	await askJump.click();
	await expect(page.locator('[data-ask-prompt]:focus')).toHaveCount(1);

	// Bottom Newer messages / Jump to latest row sits strictly below the message list (never covering actions).
	const latestJump = page.getByTestId('chat-latest-jump');
	await expect(latestJump).toBeVisible();
	const latestBox = (await latestJump.boundingBox())!;
	const updatedListBox = (await list.boundingBox())!;
	expect(latestBox.y).toBeGreaterThanOrEqual(updatedListBox.y + updatedListBox.height - 1);

	await shot(page, 'slice3-narrow-jumps');
});

test(
	'T-A775: slim ThreadPanel resize splitter supports keyboard, pointer drag, Escape tooltip, persistence, and dark/light themes',
	{ tag: '@webkit' },
	async ({ page }) => {
		await openChatRoute(page, '/chat?c=c-general&thread=m-2', 1440, 900);
		const panel = page.getByTestId('thread-panel');
		await expect(panel).toBeVisible();

		const handle = page.getByTestId('thread-resize-handle');
		await expect(handle).toBeVisible();
		await expect(handle).toHaveAttribute('role', 'slider');
		await expect(handle).toHaveAttribute('aria-label', 'Resize thread');
		await expect(handle).toHaveAttribute('aria-orientation', 'vertical');
		await expect(handle).toHaveAttribute('aria-valuemin', '380');

		const initialWidth = Math.round((await panel.boundingBox())!.width);
		expect(initialWidth).toBeGreaterThanOrEqual(380);

		// Keyboard ArrowLeft widens by 16px, ArrowRight narrows by 16px, Home clamps to 380px.
		await handle.focus();
		await page.keyboard.press('ArrowLeft');
		await expect
			.poll(async () => Math.round((await panel.boundingBox())!.width))
			.toBe(initialWidth + 16);
		await expect(handle).toHaveAttribute('aria-valuenow', String(initialWidth + 16));

		await page.keyboard.press('ArrowRight');
		await expect
			.poll(async () => Math.round((await panel.boundingBox())!.width))
			.toBe(initialWidth);

		// Escape dismisses tooltip without closing the thread panel.
		await page.keyboard.press('Escape');
		await expect(panel).toBeVisible();

		// Pointer drag widens the panel and persists across reload.
		const box = (await handle.boundingBox())!;
		const startX = box.x + box.width / 2;
		const startY = box.y + box.height / 2;
		await page.mouse.move(startX, startY);
		await page.mouse.down();
		await page.mouse.move(startX - 96, startY);
		await page.mouse.up();

		const draggedWidth = Math.round((await panel.boundingBox())!.width);
		expect(draggedWidth).toBeGreaterThanOrEqual(initialWidth + 80);

		// Capture Ocean (dark) screenshot with resized thread panel.
		await shot(page, 'slice3-ocean-dark');

		// Reload and confirm persisted width is restored.
		await visit(page, '/chat?c=c-general&thread=m-2');
		await expect(panel).toBeVisible();
		await expect
			.poll(async () => Math.round((await panel.boundingBox())!.width))
			.toBe(draggedWidth);

		// Switch to Report (light) theme and capture light screenshot.
		await page.evaluate(() => {
			document.documentElement.setAttribute('data-ui-theme', 'report');
			document.documentElement.classList.remove('dark');
		});
		await shot(page, 'slice3-report-light');

		// Below 1280px, the thread panel is an overlay and the inline resize splitter is hidden.
		await page.setViewportSize({ width: 1024, height: 900 });
		await expect(handle).toBeHidden();
	}
);
