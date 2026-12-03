import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { enterMockedOrganization } from './mock-organization';

// T-A293: leaving a focus=message deep link must replace the whole Chat address.
async function deepLink(page: Page) {
	await enterMockedOrganization(page);
	await expect(page).toHaveURL(/\/teams\/members$/);
	await visit(page, '/chat?c=c-release-v1');
	await page.getByTestId('message-list').getByTestId('replies-link').first().click();
	await expect(page).toHaveURL(/[?&]thread=/);
	const root = new URL(page.url()).searchParams.get('thread');
	const reply = page
		.getByTestId('thread-panel')
		.locator(`[data-id]:not([data-id="${root}"])`)
		.last();
	const id = await reply.getAttribute('data-id');
	expect(id).toBeTruthy();
	return {
		id: id!,
		root: root!,
		target: `/chat?c=c-release-v1&thread=${root}&m=${id}&focus=message`
	};
}

async function clientLink(page: Page, href: string) {
	await page.evaluate((target) => {
		const link = document.createElement('a');
		link.href = target;
		link.textContent = 'Open deep link';
		document.querySelector('main')?.prepend(link);
	}, href);
	await page.getByRole('link', { name: 'Open deep link' }).click();
}

const dm = (page: Page, id: string) =>
	page.getByRole('navigation', { name: 'Chat' }).locator(`[data-conversation="${id}"]`).click();

test('T-A293: a message-only lookup that resolves after a sidebar switch leaves the new URL', async ({
	page
}) => {
	const errors: string[] = [];
	page.on('pageerror', (error) => errors.push(error.message));
	const { root } = await deepLink(page);
	// The fake resolves late and ignores the abort signal: the worst case for a superseded lookup.
	await page.evaluate(async (rootId) => {
		const path = '/e2e/fakes/modules/messaging.ts';
		const { chatApi } = await import(path);
		const w = window as Window & { __lookups?: number };
		w.__lookups = 0;
		chatApi.resolveMessageLink = async () => {
			await new Promise((resolve) => setTimeout(resolve, 1500));
			w.__lookups! += 1;
			return { conversationId: 'c-release-v1', rootId, messageId: 'm-not-loaded' };
		};
	}, root);
	// The thread from deepLink stays open, as on the owner's thread=…&m=…&focus=message URL.
	await clientLink(page, '/chat?m=m-not-loaded&focus=message');
	await expect(page).toHaveURL(/[?&]m=m-not-loaded/);
	await dm(page, 'c-dm-ines');
	await expect(page).toHaveURL(/\?c=c-dm-ines$/);
	await expect
		.poll(() => page.evaluate(() => (window as Window & { __lookups?: number }).__lookups))
		.toBe(1);
	await page.waitForTimeout(500);
	expect(new URL(page.url()).search).toBe('?c=c-dm-ines');
	await expect(page.getByTestId('thread-panel')).toHaveCount(0);
	expect(errors).toEqual([]);
});

for (const entry of ['load', 'client', 'client-immediate'] as const) {
	test(`T-A293: switching conversation from the sidebar after a ${entry} message deep link clears it from the URL`, async ({
		page
	}) => {
		const errors: string[] = [];
		page.on('pageerror', (error) => errors.push(error.message));
		const { id, target } = await deepLink(page);
		if (entry === 'load') await visit(page, target);
		else {
			await dm(page, 'c-dm-sam');
			await expect(page).toHaveURL(/\?c=c-dm-sam$/);
			await clientLink(page, target);
		}
		if (entry !== 'client-immediate') {
			await expect(page.getByTestId('thread-panel').locator(`[data-id="${id}"]`)).toBeVisible();
			await expect(page).toHaveURL(new URL(target, page.url()).href);
		}
		await dm(page, 'c-dm-ines');
		await expect(page.getByTestId('thread-panel')).toHaveCount(0);
		await expect.poll(() => new URL(page.url()).search).toBe('?c=c-dm-ines');
		expect(errors).toEqual([]);
	});
}
