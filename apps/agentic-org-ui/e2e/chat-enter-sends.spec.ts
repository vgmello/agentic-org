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

test('channel composer sends Announcement with required reason and hides toggle in DMs', async ({
	page
}) => {
	const pageErrors: string[] = [];
	page.on('pageerror', (err) => pageErrors.push(err.message));
	await enterMockedOrganization(page);
	await visit(page, '/chat?c=c-release-v1');

	const composer = page.getByTestId('composer');
	const sendButton = page.getByRole('button', { name: 'Send (Enter)', exact: true });
	const toggle = page.getByLabel('Announcement');
	await expect(toggle).toBeVisible();
	await expect(toggle).not.toBeChecked();

	await page.evaluate(async () => {
		const path = '/e2e/fakes/modules/messaging.ts';
		const { chatApi } = await import(path);
		const command = chatApi.command.bind(chatApi);
		(window as unknown as { sentCalls: unknown[] }).sentCalls = [];
		chatApi.command = async (id: string, call: { method: string }) => {
			if (call.method === 'msg.send') {
				(window as unknown as { sentCalls: unknown[] }).sentCalls.push(call);
			}
			return command(id, call);
		};
	});

	await composer.fill('Release candidate is ready');
	await toggle.check();
	const reason = page.getByLabel('Reason');
	await expect(reason).toBeVisible();
	await expect(
		page.getByText(
			"Delivers passively to channel members' inboxes without waking idle agents unless @mentioned."
		)
	).toBeVisible();
	await expect(sendButton).toBeDisabled();

	await composer.press('Enter');
	await expect(page.getByRole('alert')).toContainText('Choose a reason for your announcement.');

	await reason.selectOption('ready_for_review');
	await expect(page.getByRole('alert')).toHaveCount(0);
	await expect(sendButton).toBeEnabled();

	await sendButton.click();
	await expect(toggle).not.toBeChecked();
	await expect(
		page
			.getByTestId('message-list')
			.getByTestId('message-body')
			.filter({ hasText: 'Release candidate is ready' })
	).toHaveCount(1);
	const sentCalls = await page.evaluate(
		() => (window as unknown as { sentCalls: Array<Record<string, unknown>> }).sentCalls
	);
	expect(sentCalls).toEqual([
		expect.objectContaining({
			method: 'msg.send',
			kind: 'announcement',
			reason: 'ready_for_review',
			body: 'Release candidate is ready'
		})
	]);

	await visit(page, '/chat?c=c-dm-sam');
	await expect(page.getByTestId('composer')).toBeVisible();
	await expect(page.getByLabel('Announcement')).toHaveCount(0);
	expect(pageErrors).toEqual([]);
});
