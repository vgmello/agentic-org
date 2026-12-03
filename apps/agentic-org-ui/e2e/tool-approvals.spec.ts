import { expect, test } from '@playwright/test';
import { fakeToolApprovalRoutes, UNKNOWN_TEAM_ID } from './fakes/tool-approval-routes';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { signInAsAdmin } from './web-session';

const ORG_ID = '0193a5c0-0000-7000-8000-000000000001';
const UUID_V7 = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

test(
	'TOOL-APPROVAL: approve from Inbox and Home, deny with a reason',
	{ tag: '@webkit' },
	async ({ page }) => {
		const pageErrors: string[] = [];
		page.on('pageerror', (error) => pageErrors.push(error.message));
		await signInAsAdmin(page, [
			{
				id: ORG_ID,
				name: 'Lumen Labs',
				created_at: '2026-11-18T00:00:00Z',
				recovery: 'acknowledged'
			}
		]);
		await enterMockedOrganization(page, 'Lumen Labs');
		const answered = await fakeToolApprovalRoutes(page, [
			{ employeeId: 'kai', approvalId: 'ap-1', tool: 'Bash' },
			{ employeeId: 'kai', approvalId: 'ap-2', tool: 'Edit' },
			{ employeeId: 'kai', approvalId: 'ap-3', tool: 'WebFetch' }
		]);

		await visit(page, '/inbox?mock=tool-approval');
		const row = (id: string) =>
			page.locator(`[data-triage-row="office-hq:tool_approval:kai:${id}"]`);
		await row('ap-1').click();
		const details = page.getByRole('region', { name: 'Request details' });
		await expect(details).toContainText('Approval · Tool approval');
		await expect(details.getByText('Project', { exact: true })).toHaveCount(0);
		await expect(details.getByText('Team', { exact: true })).toHaveCount(0);
		await expect(page.locator('main')).not.toContainText('tool_approval');
		await expect(page.locator('main')).not.toContainText(UNKNOWN_TEAM_ID);
		await page.getByRole('button', { name: 'Allow once', exact: true }).click();
		await expect(row('ap-1')).toHaveCount(0);
		await expect(page.locator('#triage-detail-heading')).toBeFocused();

		await row('ap-3').click();
		await page.getByRole('button', { name: 'Deny', exact: true }).click();
		await page.getByPlaceholder(/Optional reason/).fill('Not on production');
		await page.getByRole('button', { name: 'Confirm deny' }).click();
		await expect(row('ap-3')).toHaveCount(0);
		await expect(page.locator('#triage-detail-heading')).toBeFocused();

		await visit(page, '/home?mock=tool-approval');
		await expect(
			page.getByRole('heading', { name: 'Kai requests approval to use Edit' })
		).toBeVisible();
		await expect(page.locator('main')).toContainText('Tool approval');
		await expect(page.locator('main')).not.toContainText(/tool_approval|Low risk|Reversible/);
		await expect(page.locator('main')).not.toContainText(UNKNOWN_TEAM_ID);
		await page.getByRole('button', { name: 'Allow once', exact: true }).click();
		await expect.poll(() => answered.length).toBe(3);

		expect(answered).toEqual([
			{ command_id: expect.stringMatching(UUID_V7), approval_id: 'ap-1', decision: 'allow_once' },
			{
				command_id: expect.stringMatching(UUID_V7),
				approval_id: 'ap-3',
				decision: 'deny',
				reason: 'Not on production'
			},
			{ command_id: expect.stringMatching(UUID_V7), approval_id: 'ap-2', decision: 'allow_once' }
		]);
		expect(pageErrors).toEqual([]);
	}
);
