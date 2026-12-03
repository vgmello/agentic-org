import { expect, test } from '@playwright/test';
import { visit } from './ready';
import { enterMockedOrganization } from './mock-organization';

// TASK-376: one member presence, from the office, in Chat, the task Assignee list and the profile.
test('TASK-376: Chat, the Assignee list and the profile say the same presence word, and follow its changes', async ({
	page
}) => {
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await page.addInitScript(() =>
		localStorage.setItem('agentic-org.mock.presence', JSON.stringify({ sam: 'paused' }))
	);
	await enterMockedOrganization(page, 'Lumen Labs');

	await visit(page, '/chat');
	const dm = page
		.getByRole('navigation', { name: 'Chat' })
		.getByTestId('dms')
		.locator('[data-conversation=c-dm-sam]');
	await expect(dm.getByTestId('dm-status')).toHaveText('Paused');
	await page.evaluate(async () => {
		const fake =
			(await import('/e2e/fakes/presence-api.ts')) as typeof import('./fakes/presence-api');
		fake.emitPresence('sam', 'needs_you');
	});
	await expect(dm.getByTestId('dm-status')).toHaveText('Needs you');

	await visit(page, '/work/T-A44');
	await expect(page.getByLabel('Assignee').locator('option', { hasText: 'Sam Okafor' })).toHaveText(
		/^\s*Sam Okafor \(agent · Paused\)\s*$/
	);

	await visit(page, '/members/sam');
	await expect(page.locator('main header').first().locator('[data-presence]')).toHaveText('Paused');
	expect(errors).toEqual([]);
});
