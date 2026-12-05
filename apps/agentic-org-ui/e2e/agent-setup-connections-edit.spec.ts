// Organization settings › Agent setup › Connections management (T-A803 Slice 2A / T-A833):
// View/edit display name, endpoint URL (including clear_endpoint_url), concurrency cap, enable/disable,
// archive/restore + Show archived toggle, 409 stale-revision recovery, plain-member read-only guard,
// focus return, and WCAG 2.1 AA compliance in Ocean (dark) and Report (light) themes.
import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { join } from 'node:path';
import { serveAgentSetupReads } from './fakes/agent-setup-reads';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { signInAsAdmin } from './web-session';

interface FakeConnection {
	id: string;
	revision: number;
	key: string;
	name: string;
	provider_type: string;
	auth_mode: string;
	subscription_identity?: string;
	runtime_driver: string;
	endpoint_url?: string;
	enabled: boolean;
	archived: boolean;
	max_concurrent_turns: number;
	created_at: string;
	updated_at: string;
}

interface UpdateRequestBody {
	command_id: string;
	connection_id: string;
	expected_version: number;
	name?: string;
	endpoint_url?: string;
	clear_endpoint_url?: boolean;
	enabled?: boolean;
	archived?: boolean;
	max_concurrent_turns?: number;
}

function initialConnections(): FakeConnection[] {
	return [
		{
			id: 'conn-claude',
			revision: 1,
			key: 'claude-team',
			name: 'Claude (team)',
			provider_type: 'anthropic',
			auth_mode: 'subscription_cli',
			subscription_identity: 'team@lumen.dev',
			runtime_driver: 'claude_code',
			enabled: true,
			archived: false,
			max_concurrent_turns: 4,
			created_at: '2026-11-19T00:00:00Z',
			updated_at: '2026-11-19T00:00:00Z'
		},
		{
			id: 'conn-codex',
			revision: 2,
			key: 'codex-main',
			name: 'Codex',
			provider_type: 'openai',
			auth_mode: 'subscription_cli',
			subscription_identity: 'codex@lumen.dev',
			runtime_driver: 'codex',
			endpoint_url: 'https://api.openai.com/v1',
			enabled: true,
			archived: false,
			max_concurrent_turns: 2,
			created_at: '2026-11-19T00:00:00Z',
			updated_at: '2026-11-19T00:00:00Z'
		}
	];
}

async function openConnections(
	page: Page,
	options: {
		path?: string;
		forceConflictOnce?: boolean;
		removeOnConflict?: string;
		reloadDelayMs?: number;
	} = {}
) {
	const errors: string[] = [];
	const updates: UpdateRequestBody[] = [];
	const connections = initialConnections();
	let conflictNext = options.forceConflictOnce === true;
	let readCount = 0;

	page.on('pageerror', (error) => errors.push(error.message));

	await page.route(
		/\/api\/v1\/organizations\/[^/]+\/provider-connections\/update$/,
		async (route) => {
			const body = route.request().postDataJSON() as UpdateRequestBody;
			updates.push(body);
			const target = connections.find((c) => c.id === body.connection_id);
			if (!target) {
				return route.fulfill({
					status: 404,
					json: { error: { code: 'not_found', message: 'provider connection not found' } }
				});
			}
			if (conflictNext || target.revision !== body.expected_version) {
				conflictNext = false;
				target.revision += 1;
				if (options.removeOnConflict) {
					const idx = connections.findIndex((c) => c.id === options.removeOnConflict);
					if (idx !== -1) connections.splice(idx, 1);
				}
				return route.fulfill({
					status: 409,
					json: { error: { code: 'conflict', message: 'stale revision' } }
				});
			}
			if (body.name !== undefined) target.name = body.name;
			if (body.clear_endpoint_url) {
				delete target.endpoint_url;
			} else if (body.endpoint_url !== undefined) {
				target.endpoint_url = body.endpoint_url;
			}
			if (body.enabled !== undefined) target.enabled = body.enabled;
			if (body.archived !== undefined) {
				target.archived = body.archived;
				if (body.archived) target.enabled = false;
			}
			if (body.max_concurrent_turns !== undefined) {
				target.max_concurrent_turns = body.max_concurrent_turns;
			}
			target.revision += 1;
			return route.fulfill({
				status: 200,
				json: { result: { id: target.id, revision: target.revision, generation: 1 } }
			});
		}
	);

	await serveAgentSetupReads(page, {
		providerConnections: (includeArchived) => ({
			status: 200,
			json: {
				result: {
					connections: includeArchived
						? connections.map((c) => ({ ...c }))
						: connections.filter((c) => !c.archived).map((c) => ({ ...c }))
				}
			}
		})
	});

	if (options.reloadDelayMs) {
		await page.route(
			/\/api\/v1\/organizations\/[^/]+\/provider-connections(\?.*)?$/,
			async (route) => {
				if (route.request().method() !== 'GET') return route.fallback();
				readCount += 1;
				// Delay reloads (after initial load) so dialog closes before the list updates.
				if (readCount > 1) {
					await new Promise((r) => setTimeout(r, options.reloadDelayMs));
				}
				return route.fallback();
			}
		);
	}

	await signInAsAdmin(page, [
		{
			id: 'org-conn-edit',
			name: 'Lumen Labs',
			created_at: '2026-11-19T00:00:00Z',
			recovery: 'acknowledged'
		}
	]);
	await enterMockedOrganization(page, 'Lumen Labs');
	await visit(page, options.path ?? '/settings/agents/connections');
	return { errors, updates, connections };
}

test('Owner edits name/turns/endpoint, disables/re-enables, archives and restores via Show archived', async ({
	page
}) => {
	const { errors, updates } = await openConnections(page, { reloadDelayMs: 120 });
	const codexRow = page.locator('main li[data-connection="conn-codex"]');
	await expect(codexRow).toBeVisible();

	// 1. Open Edit dialog for Codex via keyboard, verify read-only Connection slug (never bare Key), edit fields & clear endpoint URL.
	const editCodex = codexRow.getByRole('button', { name: /Edit Codex/ });
	await editCodex.focus();
	await page.keyboard.press('Enter');

	const dialog = page.getByRole('dialog');
	await expect(dialog).toBeVisible();
	await expect(dialog.locator('[data-connection-slug]')).toHaveText('codex-main');
	await expect(dialog).toContainText('Connection slug');
	await expect(dialog.locator('dt', { hasText: /^Key$/ })).toHaveCount(0);

	await dialog.getByLabel('Display name').fill('Codex Production');
	await dialog.getByLabel('Endpoint URL (optional)').fill('');
	await dialog.getByLabel('Most turns at once').fill('6');
	await dialog.getByRole('button', { name: 'Save changes' }).click();

	await expect(dialog).toBeHidden();
	await expect(codexRow).toContainText('Codex Production');
	await expect(codexRow.getByRole('button', { name: /Edit Codex Production/ })).toBeFocused();
	expect(updates[0]).toMatchObject({
		connection_id: 'conn-codex',
		expected_version: 2,
		name: 'Codex Production',
		clear_endpoint_url: true,
		max_concurrent_turns: 6
	});
	expect(updates[0]).not.toHaveProperty('endpoint_url');

	// 2. Disable and re-enable Codex.
	await codexRow.getByRole('button', { name: /Edit Codex Production/ }).click();
	await expect(dialog).toBeVisible();
	const enabledCheckbox = dialog.getByRole('checkbox');
	await expect(enabledCheckbox).toBeChecked();
	await enabledCheckbox.uncheck();
	await expect(dialog).toContainText('Disabled — agents cannot start new turns');
	await dialog.getByRole('button', { name: 'Save changes' }).click();

	await expect(dialog).toBeHidden();
	await expect(codexRow.locator('[data-connection-state="disabled"]')).toContainText('Disabled');
	expect(updates[1]).toMatchObject({
		connection_id: 'conn-codex',
		expected_version: 3,
		enabled: false
	});

	await codexRow.getByRole('button', { name: /Edit Codex Production/ }).click();
	await expect(dialog).toBeVisible();
	await dialog.getByRole('checkbox').check();
	await dialog.getByRole('button', { name: 'Save changes' }).click();
	await expect(dialog).toBeHidden();
	await expect(codexRow.locator('[data-connection-state="disabled"]')).toHaveCount(0);
	expect(updates[2]).toMatchObject({
		connection_id: 'conn-codex',
		expected_version: 4,
		enabled: true
	});

	// 3. Archive Codex via inline confirmation; verify it leaves the default list after async reload and focus moves to #connections-heading (never <body>).
	await codexRow.getByRole('button', { name: /Edit Codex Production/ }).click();
	await expect(dialog).toBeVisible();
	await dialog.getByRole('button', { name: 'Archive connection' }).click();
	await expect(dialog.locator('[data-archive-confirm]')).toBeVisible();
	await dialog.getByRole('button', { name: 'Confirm archive' }).click();

	await expect(dialog).toBeHidden();
	await expect(codexRow).toHaveCount(0);
	await expect(page.locator('#connections-heading')).toBeFocused();
	expect(await page.evaluate(() => document.activeElement !== document.body)).toBe(true);
	expect(updates[3]).toMatchObject({
		connection_id: 'conn-codex',
		expected_version: 5,
		archived: true
	});

	// 4. Toggle "Show archived", see archived Codex, and restore it.
	const showArchived = page.getByRole('checkbox', { name: 'Show archived' });
	await showArchived.check();
	await expect(codexRow).toBeVisible();
	await expect(codexRow.locator('[data-connection-state="archived"]')).toContainText('Archived');

	await codexRow.getByRole('button', { name: /Edit Codex Production/ }).click();
	await expect(dialog).toBeVisible();
	await dialog.getByRole('button', { name: 'Restore connection' }).click();
	await expect(dialog).toBeHidden();
	await expect(codexRow.locator('[data-connection-state="archived"]')).toHaveCount(0);
	expect(updates[4]).toMatchObject({
		connection_id: 'conn-codex',
		expected_version: 6,
		archived: false
	});

	expect(errors).toEqual([]);
});

test('409 stale-revision conflict shows actionable Reload connections button and recovers focus if row vanished', async ({
	page
}) => {
	const { errors } = await openConnections(page, {
		forceConflictOnce: true,
		removeOnConflict: 'conn-claude',
		reloadDelayMs: 120
	});
	const claudeRow = page.locator('main li[data-connection="conn-claude"]');
	await claudeRow.getByRole('button', { name: /Edit Claude/ }).click();

	const dialog = page.getByRole('dialog');
	await dialog.getByLabel('Display name').fill('Claude Stale Save');
	await dialog.getByRole('button', { name: 'Save changes' }).click();

	await expect(dialog.getByRole('alert')).toContainText('stale revision');
	await dialog.getByRole('button', { name: 'Reload connections' }).click();
	await expect(dialog).toBeHidden();
	await expect(claudeRow).toHaveCount(0);
	await expect(page.locator('#connections-heading')).toBeFocused();
	expect(await page.evaluate(() => document.activeElement !== document.body)).toBe(true);
	expect(errors).toEqual([]);
});

test('Plain member gets read-only View dialog with zero edit, disable, or archive controls @webkit', async ({
	page
}) => {
	const { errors } = await openConnections(page, {
		path: '/settings/agents/connections?mock=as-leo'
	});
	const claudeRow = page.locator('main li[data-connection="conn-claude"]');
	await expect(claudeRow).toBeVisible();
	await expect(page.getByRole('button', { name: 'Add connection' })).toHaveCount(0);

	const viewBtn = claudeRow.getByRole('button', { name: /View Claude/ });
	await viewBtn.focus();
	await page.keyboard.press('Enter');

	const dialog = page.getByRole('dialog');
	await expect(dialog).toBeVisible();
	await expect(dialog.locator('[data-connection-slug]')).toHaveText('claude-team');
	await expect(dialog).toContainText('team@lumen.dev');
	await expect(dialog.locator('input')).toHaveCount(0);
	await expect(dialog.getByRole('button', { name: 'Save changes' })).toHaveCount(0);
	await expect(dialog.getByRole('button', { name: /Archive/ })).toHaveCount(0);
	await expect(dialog.getByRole('button', { name: /Restore/ })).toHaveCount(0);

	await page.keyboard.press('Escape');
	await expect(dialog).toBeHidden();
	await expect(viewBtn).toBeFocused();
	expect(errors).toEqual([]);
});

test('Connections list and EditConnectionDialog have 0 WCAG 2.1 AA violations in Ocean (dark) and Report (light) themes', async ({
	page
}) => {
	const evidenceDir = process.env.CAPTURE_EVIDENCE_DIR;
	const { errors } = await openConnections(page);
	await page.emulateMedia({ reducedMotion: 'reduce' });

	// Ocean (dark) theme: list + open dialog.
	await expect(page.locator('html')).toHaveAttribute('data-ui-theme', 'ocean');
	await expect(page.locator('main li[data-connection="conn-codex"]')).toBeVisible();
	const oceanListAxe = await new AxeBuilder({ page })
		.include('main')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(oceanListAxe.violations).toEqual([]);

	await page
		.locator('main li[data-connection="conn-codex"]')
		.getByRole('button', { name: /Edit Codex/ })
		.click();
	await expect(page.getByRole('dialog')).toBeVisible();
	const oceanDialogAxe = await new AxeBuilder({ page })
		.include('[role="dialog"]')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(oceanDialogAxe.violations).toEqual([]);
	if (evidenceDir) {
		await page.screenshot({ path: join(evidenceDir, 'connections-edit-ocean-dark.png') });
	}
	await page.keyboard.press('Escape');
	await expect(page.getByRole('dialog')).toBeHidden();

	// Report (light) theme: list + open dialog.
	await visit(page, '/settings/agents/connections?theme=report');
	await expect(page.locator('html')).toHaveAttribute('data-ui-theme', 'report');
	await expect(page.locator('main li[data-connection="conn-codex"]')).toBeVisible();
	const reportListAxe = await new AxeBuilder({ page })
		.include('main')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(reportListAxe.violations).toEqual([]);

	await page
		.locator('main li[data-connection="conn-codex"]')
		.getByRole('button', { name: /Edit Codex/ })
		.click();
	await expect(page.getByRole('dialog')).toBeVisible();
	const reportDialogAxe = await new AxeBuilder({ page })
		.include('[role="dialog"]')
		.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
		.analyze();
	expect(reportDialogAxe.violations).toEqual([]);
	if (evidenceDir) {
		await page.screenshot({ path: join(evidenceDir, 'connections-edit-report-light.png') });
	}

	expect(errors).toEqual([]);
});
