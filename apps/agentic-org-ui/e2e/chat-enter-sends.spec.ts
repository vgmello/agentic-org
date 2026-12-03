import { expect, test } from '@playwright/test';
import { visit } from './ready';
import { enterMockedOrganization } from './mock-organization';

declare global {
	interface Window {
		releaseChatSend: () => void;
	}
}

test(
	'Enter sends and the message stays visible until confirmed; Shift+Enter adds a line',
	{ tag: '@webkit' },
	async ({ page }) => {
		const pageErrors: string[] = [];
		page.on('pageerror', (err) => pageErrors.push(err.message));
		await enterMockedOrganization(page);
		await expect(page).toHaveURL(/\/teams\/members$/);
		await visit(page, '/chat?c=c-release-v1');
		const list = page.getByTestId('message-list');
		await expect(list).toBeVisible();
		// Hold the office's answer so the message is only pending.
		await page.evaluate(async () => {
			const path = '/e2e/fakes/modules/messaging.ts';
			const { chatApi } = await import(path);
			const command = chatApi.command.bind(chatApi);
			chatApi.command = async (id: string, call: { method: string }) => {
				if (call.method === 'msg.send')
					await new Promise<void>((resolve) => {
						window.releaseChatSend = resolve;
					});
				return command(id, call);
			};
		});

		const composer = page.getByTestId('composer');
		await composer.fill('first line');
		await composer.press('Shift+Enter');
		await composer.pressSequentially('second line');
		await expect(composer).toHaveValue('first line\nsecond line');
		await expect(page.getByTestId('sending')).toHaveCount(0);

		await composer.press('Enter');
		const body = list.getByTestId('message-body').filter({ hasText: 'second line' });
		await expect(page.getByTestId('sending')).toBeVisible();
		await expect(body).toHaveCount(1);

		// A live reload while the send is unconfirmed must not remove the row.
		await page.evaluate(() => {
			Object.defineProperty(document, 'visibilityState', { value: 'visible', configurable: true });
			document.dispatchEvent(new Event('visibilitychange'));
		});
		await expect(page.getByTestId('sending')).toBeVisible();
		await expect(body).toHaveCount(1);

		await page.evaluate(() => window.releaseChatSend());
		await expect(page.getByTestId('sending')).toHaveCount(0);
		await expect(body).toHaveCount(1);
		expect(pageErrors).toEqual([]);
	}
);
