import { expect, type Locator, type Page } from '@playwright/test';

/** Returns the visible Members trigger, expanding the <1000px Details drawer first when needed. */
export async function resolveMembersOpener(page: Page): Promise<Locator> {
	const headerButton = page.getByTestId('members-button');
	if (await headerButton.isVisible()) return headerButton;
	const detailsToggle = page.getByTestId('chat-details-toggle');
	await expect(detailsToggle).toBeVisible();
	if ((await detailsToggle.getAttribute('aria-expanded')) !== 'true') {
		await detailsToggle.click();
	}
	const detailsButton = page.getByTestId('details-members-button');
	await expect(detailsButton).toBeVisible();
	return detailsButton;
}

/** Opens the toggled in-conversation search row if closed and returns the search input. */
export async function openChatSearch(page: Page): Promise<Locator> {
	const input = page.getByTestId('chat-search');
	if (!(await input.isVisible())) {
		await page.getByTestId('chat-search-toggle').click();
		await expect(input).toBeVisible();
	}
	return input;
}
