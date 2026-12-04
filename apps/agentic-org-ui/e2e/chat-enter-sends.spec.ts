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
		const sendButton = page.getByRole('button', { name: 'Send (Enter)', exact: true });
		await expect(sendButton).toBeVisible();
		await composer.fill('first line');
		await composer.press('Shift+Enter');
		await composer.pressSequentially('second line');
		await expect(composer).toHaveValue('first line\nsecond line');
		await expect(page.getByTestId('sending')).toHaveCount(0);

		await composer.press('Enter');
		const body = list.getByTestId('message-body').filter({ hasText: 'second line' });
		const row = list.getByTestId('message').filter({ hasText: 'second line' });
		// Instant 0ms optimistic render: zero 'Sending…' flash, visible immediately as a normal row.
		await expect(page.getByTestId('sending')).toHaveCount(0);
		await expect(body).toHaveCount(1);
		await expect(row).toHaveAttribute('data-id', /^pending-/);

		// A live reload while the send is unconfirmed must not remove the row or flash 'Sending…'.
		await page.evaluate(() => {
			Object.defineProperty(document, 'visibilityState', { value: 'visible', configurable: true });
			document.dispatchEvent(new Event('visibilitychange'));
		});
		await expect(page.getByTestId('sending')).toHaveCount(0);
		await expect(body).toHaveCount(1);

		await page.evaluate(() => window.releaseChatSend());
		await expect(page.getByTestId('sending')).toHaveCount(0);
		await expect(body).toHaveCount(1);
		await expect(row).not.toHaveAttribute('data-id', /^pending-/);

		// Toggling Enter sends updates the submit button accessible shortcut label.
		await page.getByLabel('Enter sends').uncheck();
		await expect(page.getByRole('button', { name: 'Send (⌘ Enter)', exact: true })).toBeVisible();
		expect(pageErrors).toEqual([]);
	}
);
