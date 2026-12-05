import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { shot } from './shot';
import { enterMockedOrganization } from './mock-organization';
import { signInAsAdmin } from './web-session';

async function openOffice(page: Page, createPath = '/create') {
	await enterMockedOrganization(page, 'Topbar reference', createPath);
	await expect(page).toHaveURL(/\/teams\/members$/);
	await visit(page, '/activity');
	await expect(
		page.getByRole('heading', { level: 1, name: 'Activity', exact: true })
	).toBeVisible();
}

test(
	'TASK-98.5: Activity opens the authorized thread and restores focus on Escape or Back',
	{ tag: '@webkit' },
	async ({ page }) => {
		const organization = {
			id: 'org-activity-image',
			name: 'Activity attachments',
			created_at: '2026-11-18T00:00:00Z',
			recovery: 'acknowledged' as const
		};
		await signInAsAdmin(page, [organization]);
		await enterMockedOrganization(page, organization.name);
		const image = Buffer.from(
			'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC',
			'base64'
		);
		await page.route('**/attachments/0193a5c0-0000-7000-8000-000000000096', (route) =>
			route.fulfill({ contentType: 'image/png', body: image })
		);
		await page
			.getByRole('navigation', { name: 'Main', exact: true })
			.getByRole('link', { name: 'Activity', exact: true })
			.click();
		await expect(page).toHaveURL(/\/activity$/);
		await page.evaluate(() => {
			window.history.replaceState(window.history.state, '', '/activity?mock=threadimage');
		});
		await page.getByRole('main').getByRole('button', { name: 'Activity', exact: true }).click();
		const opener = page
			.getByRole('button', { name: 'Open thread with Mira Castillo', exact: true })
			.first();
		await opener.click();
		const thread = page.getByRole('dialog', { name: 'Thread with Mira Castillo' });
		await expect(thread.getByText('Milestone one: your part and status please')).toBeVisible();
		await expect(thread.getByText("This message isn't shared with you.")).toBeVisible();
		await expect(thread.getByRole('link', { name: 'Reply in Chat' })).toHaveCount(0);
		await expect(thread.getByTestId('thread-owner-line')).toHaveText(
			/^Read-only\. To respond, message /
		);
		await page.keyboard.press('Escape');
		await expect(thread).toBeHidden();
		await expect(opener).toBeFocused();

		const activityPage = page.url();
		await opener.click();
		await expect(thread).toBeVisible();
		const preview = thread.getByRole('button', { name: 'View Thread map.png' });
		await preview.click();
		const lightbox = page.getByTestId('image-lightbox');
		await expect(lightbox.getByRole('img', { name: 'Thread map.png' })).toBeVisible();
		await shot(page, 'activity-thread-image');
		await page.evaluate(() => window.history.back());
		await expect(lightbox).toBeHidden();
		await expect(page).toHaveURL(activityPage);
		await expect(preview).toBeFocused();
		await page.evaluate(() => window.history.back());
		await expect(thread).toBeHidden();
		await expect(page).toHaveURL(activityPage);
		await expect(opener).toBeFocused();
		await page.goBack();
		await expect(page).toHaveURL(/\/teams\/members$/);
	}
);

test(
	'TASK-98.5: Activity loads earlier thread messages and keeps replies after a failed page',
	{ tag: '@webkit' },
	async ({ page }) => {
		await enterMockedOrganization(page);
		await visit(page, '/activity?mock=threadpaged');
		await page.getByRole('main').getByRole('button', { name: 'Activity', exact: true }).click();
		await page
			.getByRole('button', { name: 'Open thread with Mira Castillo', exact: true })
			.first()
			.click();
		const thread = page.getByRole('dialog', { name: 'Thread with Mira Castillo' });
		const recent = thread.getByText('Milestone one: your part and status please', { exact: true });
		const earlier = thread.getByText('Earlier thread message', { exact: true });
		const loadOlder = thread.getByRole('button', { name: 'Load older messages' });
		await expect(recent).toBeVisible();
		await expect(earlier).toHaveCount(0);
		await loadOlder.click();
		await expect(thread.getByRole('alert')).toHaveText('The office could not load older messages.');
		await expect(recent).toHaveCount(1);

		await loadOlder.focus();
		await page.keyboard.press('Enter');
		await expect(earlier).toBeVisible();
		await expect(thread.getByRole('listitem').first()).toContainText('Earlier thread message');
		await expect(recent).toHaveCount(1);
		await expect(loadOlder).toHaveCount(0);
		await expect(thread.getByRole('list', { name: 'Messages' })).toBeFocused();
		await shot(page, 'activity-thread-older');

		const previousAttachment = thread.getByText('Previous brief.pdf', { exact: true });
		await expect(previousAttachment).toBeVisible();
		await page.evaluate(() => {
			window.dispatchEvent(
				new CustomEvent('mock-activity-thread-invalidated', { detail: 'updated' })
			);
		});
		await expect(thread.getByText('Reply posted while this thread was open')).toBeVisible();
		await expect(thread.getByText('Updated brief.pdf', { exact: true })).toBeVisible();
		await expect(previousAttachment).toHaveCount(0);
		await expect(earlier).toHaveCount(1);
		await expect(recent).toHaveCount(1);
		await expect(loadOlder).toHaveCount(0);
		await shot(page, 'activity-thread-refreshed');
	}
);

test('TASK-98.5: Activity clears the open thread when the office withdraws access', async ({
	page
}) => {
	await enterMockedOrganization(page);
	await visit(page, '/activity?mock=threadpaged-revoked');
	await page.getByRole('main').getByRole('button', { name: 'Activity', exact: true }).click();
	await page
		.getByRole('button', { name: 'Open thread with Mira Castillo', exact: true })
		.first()
		.click();
	const thread = page.getByRole('dialog', { name: 'Thread with Mira Castillo' });
	await expect(thread.getByRole('list', { name: 'Messages' })).toBeVisible();
	await thread.getByRole('button', { name: 'Load older messages' }).click();
	const revoked = page.getByRole('dialog', { name: 'Conversation unavailable' });
	await expect(revoked.getByText('That conversation is no longer available.')).toBeVisible();
	await expect(revoked.getByRole('list', { name: 'Messages' })).toHaveCount(0);
	await expect(thread).toHaveCount(0);
});

test(
	'TASK-98.5: Activity revalidates a single-page thread on office invalidation',
	{ tag: '@webkit' },
	async ({ page }) => {
		await enterMockedOrganization(page);
		await visit(page, '/activity?mock=threadinvalidation');
		await page.getByRole('main').getByRole('button', { name: 'Activity', exact: true }).click();
		const main = page.getByRole('main');
		const preview = main.getByText(
			'Milestone one, today: everyone updates their task before the stand-up.',
			{ exact: true }
		);
		const sibling = main.getByText('Another message in the same conversation.', { exact: true });
		const attachment = main.getByText('Milestone brief.pdf', { exact: true });
		const opener = main.getByRole('button', { name: 'Open thread with 7 members', exact: true });
		await expect(preview).toBeVisible();
		await expect(sibling).toBeVisible();
		await expect(attachment).toBeVisible();
		await expect(opener).toHaveCount(2);
		await main
			.getByRole('listitem')
			.filter({ hasText: 'Milestone one, today:' })
			.getByRole('button', { name: 'Open thread with 7 members', exact: true })
			.click();
		const thread = page.getByRole('dialog', { name: 'Thread with 7 members' });
		const messages = thread.getByRole('list', { name: 'Messages' });
		const reply = thread.getByRole('link', { name: 'Reply in Chat' });
		await expect(messages).toBeVisible();
		await expect(reply).toBeVisible();
		await expect(thread.getByRole('button', { name: 'Load older messages' })).toHaveCount(0);

		const invalidate = (detail: 'unavailable' | 'revoked') =>
			page.evaluate(
				(detail) =>
					new Promise<void>((resolve) => {
						window.addEventListener(
							'mock-activity-thread-revalidated',
							() => setTimeout(resolve, 0),
							{ once: true }
						);
						window.dispatchEvent(new CustomEvent('mock-activity-thread-invalidated', { detail }));
					}),
				detail
			);
		await invalidate('unavailable');
		await expect(messages).toBeVisible();
		await expect(reply).toBeVisible();

		await invalidate('revoked');
		const revoked = page.getByRole('dialog', { name: 'Conversation unavailable' });
		await expect(revoked.getByText('This conversation is not available to you.')).toBeVisible();
		await expect(revoked.getByRole('list', { name: 'Messages' })).toHaveCount(0);
		await expect(revoked.getByRole('link', { name: 'Reply in Chat' })).toHaveCount(0);
		await expect(thread).toHaveCount(0);
		await shot(page, 'activity-thread-revoked');
		await page.keyboard.press('Escape');
		await expect(revoked).toBeHidden();
		await expect(preview).toHaveCount(0);
		await expect(sibling).toHaveCount(0);
		await expect(attachment).toHaveCount(0);
		await expect(opener).toHaveCount(0);
		await expect(
			main.getByRole('button', { name: 'Open thread with Mira Castillo' }).first()
		).toBeVisible();
		await expect(main.locator('.stream-body')).toBeFocused();
		await shot(page, 'activity-revoked-row-removed');
	}
);

test(
	'TASK-98.5: Activity reconciles conversation access without opening a thread',
	{ tag: '@webkit' },
	async ({ page }) => {
		await enterMockedOrganization(page);
		await visit(page, '/activity?mock=conversationaccess');
		const main = page.getByRole('main');
		await main.getByRole('button', { name: 'Activity', exact: true }).click();
		const sibling = main.getByText('Another message in the same conversation.', { exact: true });
		const attachment = main.getByText('Milestone brief.pdf', { exact: true });
		const mailboxPreview = main.getByText('Message-only Inbox preview.', { exact: true });
		const unrelated = main.getByRole('button', { name: 'Open thread with Mira Castillo' }).first();
		const notify = (detail: 'revoked' | 'granted') =>
			page.evaluate((detail) => {
				window.dispatchEvent(new CustomEvent('mock-activity-conversation-access', { detail }));
			}, detail);

		await expect(sibling).toBeVisible();
		await expect(attachment).toBeVisible();
		await expect(mailboxPreview).toBeVisible();
		await notify('revoked');
		await expect(sibling).toHaveCount(0);
		await expect(attachment).toHaveCount(0);
		await expect(mailboxPreview).toHaveCount(0);
		await expect(unrelated).toBeVisible();
		await shot(page, 'activity-live-conversation-denied');

		await notify('granted');
		await expect(sibling).toBeVisible();
		await expect(attachment).toBeVisible();
		await expect(mailboxPreview).toBeVisible();
		await expect(unrelated).toBeVisible();
		await shot(page, 'activity-live-conversation-restored');
	}
);

test(
	'Escape after asking Tess a question returns focus to the opener',
	{ tag: '@webkit' },
	async ({ page }) => {
		await enterMockedOrganization(page, 'Topbar reference');
		const opener = page.getByRole('button', { name: /^Tess — Chief of staff/ });
		await opener.click();
		const tessPanel = page.getByTestId('tess-panel');
		await tessPanel.getByRole('button', { name: 'Budget, offices & active agents' }).click();
		await expect(tessPanel).toContainText('agents active');
		await page.keyboard.press('Escape');
		await expect(tessPanel).toBeHidden();
		await expect(opener).toBeFocused();
	}
);

// ExecutiveCommandBar replaces the retired ShellTopbar & New menu: Cmd+K search/commands and Tess Side Panel.
test('Command bar Cmd+K navigates cleanly and Ask Tess answers live questions with focus return', async ({
	page
}) => {
	await enterMockedOrganization(page, 'Topbar reference');
	const cmdTrigger = page.getByRole('button', { name: 'Search (⌘K)' });
	await expect(cmdTrigger).toBeVisible();
	await page.keyboard.press('ControlOrMeta+k');
	const dialog = page.getByRole('dialog', { name: 'Command palette' });
	await expect(dialog).toBeVisible();
	await expect(dialog.getByRole('combobox')).toBeFocused();
	await dialog.getByRole('combobox').fill('Go to Work');
	await page.keyboard.press('Enter');
	await expect(dialog).toBeHidden();
	await expect(page).toHaveURL(/\/work$/);
	await expect(page.locator('#shell-page-title')).toContainText('Work');

	// Tess opens from the sidebar's Chief of staff button (the dock pill is hidden by default).
	const askButton = page.getByRole('button', { name: /^Tess — Chief of staff/ });
	await askButton.click();
	const tessPanel = page.getByTestId('tess-panel');
	await expect(tessPanel).toBeVisible();
	await tessPanel.getByRole('button', { name: 'Budget, offices & active agents' }).click();
	await expect(tessPanel).toContainText('agents active');
	await expect(tessPanel).toContainText('Offline quick summary · Local data only');
	await page.keyboard.press('Escape');
	await expect(tessPanel).toBeHidden();

	// Hire page retains its heading, document title and non-dialog form directly from Members.
	await visit(page, '/teams/members');
	await page.getByRole('link', { name: 'Hire an agent', exact: true }).click();
	await expect(page).toHaveURL(/\/teams\/hire$/);
	const hireHeading = page.getByRole('heading', {
		level: 2,
		name: 'Hire an agent',
		exact: true
	});
	await expect(hireHeading).toBeVisible();
	await expect(hireHeading).toBeFocused();
	await expect(page).toHaveTitle('Hire an agent · Teams · Agentic Org');
	await expect(page.getByRole('dialog')).toHaveCount(0);
	await expect(page.getByRole('heading', { level: 3, name: 'Describe the hire' })).toBeVisible();
});

for (const width of [720, 960]) {
	test(
		`BUG-70 chrome: desktop hides the mobile header and keeps sidebar controls at ${width}px`,
		{ tag: '@webkit' },
		async ({ page }) => {
			await page.setViewportSize({ width, height: 900 });
			await openOffice(page);
			await expect(page.locator('header.exec-topbar')).toBeHidden();
			await expect(page.locator('#shell-page-title')).toHaveText('Activity');
			await shot(page, `bug70-chrome-${width}`);
			const aside = page.getByRole('complementary', { name: 'Sidebar', exact: true });
			await expect(aside).toBeVisible();
			const asideBox = (await aside.boundingBox())!;
			expect(Math.round(asideBox.width)).toBe(264);
			// Desktop Search and Tess live in the sidebar; <main> sits beside it with no horizontal overflow.
			await expect(aside.getByTestId('sidebar-search-trigger')).toBeVisible();
			await expect(aside.getByRole('button', { name: /^Tess — Chief of staff/ })).toBeVisible();
			const mainBox = (await page.getByRole('main').boundingBox())!;
			expect(mainBox.x).toBeGreaterThanOrEqual(264 - 0.5);
			expect(mainBox.x + mainBox.width).toBeLessThanOrEqual(width + 0.5);
		}
	);
}

test(
	'BUG-70 topbar: the current mobile Menu, area label and command bar remain accessible',
	{ tag: '@webkit' },
	async ({ page }) => {
		await page.setViewportSize({ width: 320, height: 600 });
		await openOffice(page);
		const menu = page.getByRole('button', { name: 'Menu', exact: true });
		await expect(menu).toBeVisible();
		await expect(menu.locator('..')).toContainText('Activity');
		await expect(page.locator('#shell-page-title')).toHaveText('Activity');
		const header = page.locator('header.exec-topbar');
		await expect(header.getByTestId('mobile-search-trigger')).toBeVisible();
		const bounds = (await header.boundingBox())!;
		expect(bounds.height).toBeGreaterThanOrEqual(56);
		expect(bounds.x + bounds.width).toBeLessThanOrEqual(320);
		await menu.press('Enter');
		await expect(page.getByRole('dialog', { name: 'Main navigation' })).toBeVisible();
		await page.keyboard.press('Escape');
		await expect(menu).toBeFocused();
		await shot(page, 'bug70-mobile-header');
	}
);

for (const width of [320, 720]) {
	test(
		`BUG-70 chrome: route navigation retains the heading id and focusability at ${width}px`,
		{ tag: '@webkit' },
		async ({ page }) => {
			await page.setViewportSize({ width, height: 600 });
			await openOffice(page);
			if (width < 640) {
				await page.getByRole('button', { name: 'Menu', exact: true }).press('Enter');
				await page
					.getByRole('dialog', { name: 'Main navigation' })
					.getByRole('link', { name: 'Work', exact: true })
					.press('Enter');
			} else
				await page
					.getByRole('navigation', { name: 'Main', exact: true })
					.getByRole('link', { name: 'Work', exact: true })
					.press('Enter');
			await expect(page).toHaveURL(/\/work$/);
			const heading = page.getByRole('heading', { level: 1, name: 'Work', exact: true });
			await expect(heading).toHaveAttribute('id', 'shell-page-title');
			await shot(page, `bug70-heading-focus-${width}`);
			await expect(heading).toBeFocused();
		}
	);
}

// Explicit route/label pairs keep the oracle independent of the navigation implementation.
const shellRoutes = [
	['/home', 'Home', 'h1'],
	['/inbox', 'Inbox', 'h1'],
	['/projects', 'Projects', 'Projects'],
	['/projects/beacon', 'Projects', 'Beacon'],
	['/work', 'Work', 'h1'],
	['/chat', 'Chat', 'Chat'],
	['/activity', 'Activity', 'h1'],
	['/teams', 'Teams', 'Teams'],
	['/teams/members', 'Teams', 'Members'],
	['/settings', 'Organization settings', 'General'],
	['/preferences', 'Your preferences', 'Your preferences']
] as const;

async function expectHeaderFits(
	page: Page,
	area: string,
	headingKind: string,
	width: number,
	textScale: number
) {
	const header = page.locator('header.exec-topbar');
	const aside = page.getByRole('complementary', { name: 'Sidebar', exact: true });
	const main = page.getByRole('main');
	if (width < 640) {
		await expect(header).toBeVisible();
		const box = (await header.boundingBox())!;
		expect(box.height).toBeGreaterThanOrEqual(44);
		expect(box.height).toBeLessThanOrEqual(315);
		expect(box.x).toBeGreaterThanOrEqual(0);
		expect(box.x + box.width).toBeLessThanOrEqual(width + 0.5);
	} else {
		// Desktop hides MobileHeaderBar (`min-[640px]:hidden`) and docks the sidebar beside <main>.
		// At 200% text (< 40rem = 1280px), the sidebar reflows to a 4rem rail (SHELL-30).
		const expectedSidebarWidth = width >= 640 * textScale ? 264 : 64 * textScale;
		await expect(header).toBeHidden();
		await expect(aside).toBeVisible();
		await expect
			.poll(async () => Math.round((await aside.boundingBox())?.width ?? 0))
			.toBe(expectedSidebarWidth);
		await expect
			.poll(async () => (await main.boundingBox())?.x ?? -1)
			.toBeGreaterThanOrEqual(expectedSidebarWidth - 0.5);
		const mainBox = (await main.boundingBox())!;
		expect(mainBox.x + mainBox.width).toBeLessThanOrEqual(width + 0.5);
	}
	const heading =
		headingKind === 'h1'
			? page.locator('#shell-page-title')
			: area === 'Chat'
				? page
						.getByRole('main')
						.getByRole('heading', { level: 2, name: headingKind === 'Chat' ? /^#/ : headingKind })
				: page
						.getByRole('main')
						.getByRole('heading', { name: new RegExp(`^${headingKind}`) })
						.first();
	await expect(heading).toBeVisible();
	if (headingKind === 'h1') {
		await expect(heading).toHaveAttribute('tabindex', '-1');
	}
	// Measure painted visible text glyphs on the destination heading (excluding .sr-only spans)
	// so overflowing or clipped words fail at 200% text.
	const headingGlyphs = await heading.evaluate((element) => {
		const box = element.getBoundingClientRect();
		const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
		const rects: { left: number; right: number; top: number; bottom: number; width: number }[] = [];
		while (walker.nextNode()) {
			const node = walker.currentNode;
			const parent = node.parentElement;
			if (!node.textContent?.trim() || parent?.closest('.sr-only')) continue;
			const range = document.createRange();
			range.selectNodeContents(node);
			for (const rect of range.getClientRects()) {
				if (rect.width > 0 && rect.height > 0) {
					rects.push({
						left: rect.left,
						right: rect.right,
						top: rect.top,
						bottom: rect.bottom,
						width: rect.width
					});
				}
			}
		}
		const mainRect = document.querySelector('main')!.getBoundingClientRect();
		return {
			count: rects.length,
			fitsBox: rects.every(
				(rect) =>
					rect.left >= box.left - 1 &&
					rect.right <= box.right + 1 &&
					rect.top >= box.top - 2 &&
					rect.bottom <= box.bottom + 2
			),
			fitsMainAndViewport: rects.every(
				(rect) =>
					rect.left >= Math.max(0, mainRect.left) - 1 &&
					rect.right <= Math.min(innerWidth, mainRect.right) + 1 &&
					rect.top >= Math.max(0, mainRect.top) - 2 &&
					rect.bottom <= Math.min(innerHeight, mainRect.bottom) + 2
			)
		};
	});
	expect(headingGlyphs.count).toBeGreaterThan(0);
	expect(headingGlyphs.fitsBox).toBe(true);
	expect(headingGlyphs.fitsMainAndViewport).toBe(true);

	const menu = page.getByRole('button', { name: 'Menu', exact: true });
	if (width < 640) {
		await expect(menu).toBeVisible();
		const button = (await menu.boundingBox())!;
		expect(button.x).toBeGreaterThanOrEqual(0);
		expect(button.x + button.width).toBeLessThanOrEqual(width);
		const mobileBar = menu.locator('..');
		await expect(mobileBar).toContainText(area);
		const mobileLabel = mobileBar.locator(':scope > span').last();
		const labelGlyphs = await mobileLabel.evaluate((element) => {
			const bar = element.parentElement!.getBoundingClientRect();
			const menuBox = element.parentElement!.querySelector('button')!.getBoundingClientRect();
			const range = document.createRange();
			range.selectNodeContents(element);
			const rects = Array.from(range.getClientRects(), (rect) => ({
				left: rect.left,
				right: rect.right,
				top: rect.top,
				bottom: rect.bottom,
				width: rect.width
			})).filter((rect) => rect.width > 0);
			return {
				count: rects.length,
				fitsBar: rects.every(
					(rect) =>
						rect.left >= menuBox.right - 1 &&
						rect.right <= Math.min(bar.right, innerWidth) + 1 &&
						rect.top >= bar.top - 1 &&
						rect.bottom <= bar.bottom + 1
				)
			};
		});
		expect(labelGlyphs.count).toBeGreaterThan(0);
		expect(labelGlyphs.fitsBar).toBe(true);
	} else {
		await expect(menu).not.toBeVisible();
	}
}

for (const width of [320, 640, 960, 1280]) {
	for (const textScale of [1, 2]) {
		test(
			`BUG-70 preflight: all shell render paths at ${width}px and ${textScale * 100}% text`,
			{ tag: '@webkit' },
			async ({ page }) => {
				test.setTimeout(120_000);
				await page.setViewportSize({ width, height: 900 });
				await openOffice(page);
				for (const [path, area, headingKind] of shellRoutes) {
					await visit(page, path);
					await page.addStyleTag({
						content: `html { font-size: ${textScale * 100}% !important; }`
					});
					await expectHeaderFits(page, area, headingKind, width, textScale);
					await shot(
						page,
						`bug70-${path.slice(1).replaceAll('/', '-')}-${width}-text${textScale * 100}`,
						{
							context:
								width < 640
									? page.locator('header.exec-topbar')
									: page.getByRole('complementary', { name: 'Sidebar', exact: true })
						}
					);
				}
			}
		);
	}
}

for (const [path, area, headingKind, state] of [
	['/teams/members?mock=empty', 'Teams', 'No members yet', 'empty'],
	['/teams/members?mock=fails', 'Teams', 'Members', 'failure'],
	['/chat?chat=offline&c=c-general', 'Chat', 'Chat', 'offline'],
	['/chat?chat=fail&c=c-general', 'Chat', 'Chat', 'failure']
] as const) {
	test(
		`BUG-70 preflight: ${path} keeps the header in the ${state} fixture`,
		{ tag: '@webkit' },
		async ({ page }) => {
			await page.setViewportSize({ width: 320, height: 900 });
			await openOffice(page);
			await visit(page, path);
			if (area === 'Teams' && state === 'empty')
				await expect(
					page.getByRole('heading', { name: 'No members yet', exact: true })
				).toBeVisible();
			else if (area === 'Teams')
				await expect(page.getByText("Couldn't load the members", { exact: true })).toBeVisible();
			else if (state === 'offline') await expect(page.getByTestId('office-down')).toBeVisible();
			else {
				const composer = page.getByTestId('composer').first();
				await composer.fill('Header failure fixture');
				await composer.press('Control+Enter');
				await expect(page.getByTestId('not-delivered')).toContainText(
					"Couldn't deliver this message"
				);
			}
			await expectHeaderFits(page, area, headingKind, 320, 1);
			await shot(page, `bug70-fixture-${area.toLowerCase()}-${state}`, {
				context: page.locator('header.exec-topbar')
			});
		}
	);
}

test(
	'BUG-70 preflight: stopped office fixture keeps chrome at 200% text',
	{ tag: '@webkit' },
	async ({ page }) => {
		await page.setViewportSize({ width: 320, height: 900 });
		await openOffice(page, '/create?office=crashed');
		await page.getByRole('button', { name: 'Menu', exact: true }).press('Enter');
		await expect(
			page
				.getByRole('dialog', { name: 'Main navigation' })
				.getByRole('link', { name: /^HQ office · / })
		).toHaveAccessibleName('HQ office · Stopped');
		await page.keyboard.press('Escape');
		await page.addStyleTag({ content: 'html { font-size: 200% !important; }' });
		await expectHeaderFits(page, 'Activity', 'h1', 320, 2);
		await shot(page, 'bug70-fixture-stopped-text200', {
			context: page.locator('header.exec-topbar')
		});
	}
);

test(
	'BUG-70 chrome: breakpoint boundaries, fixed chrome and 264px sidebar preserve navigation geometry',
	{ tag: '@webkit' },
	async ({ page }) => {
		await openOffice(page);
		for (const width of [639, 640, 959, 960, 1023, 1024]) {
			await page.setViewportSize({ width, height: 600 });
			await expectHeaderFits(page, 'Activity', 'h1', width, 1);
			const pinnedChrome =
				width < 640
					? page.locator('header.exec-topbar')
					: page.getByRole('complementary', { name: 'Sidebar', exact: true });
			const box = (await pinnedChrome.boundingBox())!;
			expect(box.y).toBeGreaterThanOrEqual(0);
			expect(box.y).toBeLessThanOrEqual(1);
			// Verify <main> genuinely scrolls via user mouse wheel while the shell chrome stays pinned outside <main>.
			await expect(page.locator('main header.exec-topbar')).toHaveCount(0);
			const main = page.getByRole('main');
			await main.evaluate((el) => {
				const spacer = document.createElement('div');
				spacer.dataset.topbarScrollSpacer = 'true';
				spacer.style.height = '1200px';
				el.append(spacer);
				el.scrollTop = 0;
			});
			try {
				const beforeTop = (await pinnedChrome.boundingBox())!.y;
				const mainBox = (await main.boundingBox())!;
				await page.mouse.move(
					mainBox.x + mainBox.width / 2,
					Math.min(mainBox.y + mainBox.height / 2, 580)
				);
				await page.mouse.wheel(0, 600);
				await expect.poll(() => main.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
				const afterTop = (await pinnedChrome.boundingBox())!.y;
				expect(Math.abs(afterTop - beforeTop)).toBeLessThanOrEqual(1);
			} finally {
				await main.evaluate((el) => {
					el.scrollTop = 0;
					el.querySelector('[data-topbar-scroll-spacer]')?.remove();
				});
			}
			if (width >= 640) {
				await expect
					.poll(async () => Math.round((await pinnedChrome.boundingBox())?.width ?? 0))
					.toBe(264);
			}
			await shot(page, `bug70-boundary-${width}`, { context: pinnedChrome });
		}
	}
);
