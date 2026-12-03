// Work items (plan step 5: work-items-ux, feature-requests-ux, costs-and-insights-ux §2 and §4),
// against e2e/fakes/modules/workitems.ts (zero static mocks in src/).
import { expect, test, type Page } from '@playwright/test';
import { visit } from './ready';
import { shot } from './shot';
import { enterMockedOrganization } from './mock-organization';

const evidenceImage = Buffer.from(
	'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC',
	'base64'
);

async function open(page: Page, url = '/work') {
	await enterMockedOrganization(page, 'Lumen Labs');
	await visit(page, url);
}

test('TASK-98.5: post a shared comment containing only a file and download it', async ({
	page
}) => {
	await open(page, '/work/T-A40');
	const discussion = page.getByTestId('discussion-section');
	await discussion.getByLabel('Attach files').setInputFiles({
		name: 'shared-evidence.txt',
		mimeType: 'text/plain',
		buffer: Buffer.from('Shared task evidence')
	});
	await expect(discussion.getByTestId('staged-attachment')).toHaveAttribute('data-status', 'ready');
	await discussion.getByRole('button', { name: 'Post shared comment', exact: true }).click();
	const attachment = discussion
		.getByTestId('document-attachment-chip')
		.filter({ hasText: 'shared-evidence.txt' });
	await expect(attachment).toBeVisible();
	const download = page.waitForEvent('download');
	await attachment.getByTestId('download-attachment').click();
	expect((await download).suggestedFilename()).toBe('shared-evidence.txt');
});

test('TASK-98.5: reopen an unconfirmed task after queue navigation and retry the original save', async ({
	page
}) => {
	await open(page, '/work?mock=create-unknown');
	const newTask = page.getByRole('button', { name: 'New task' });
	await newTask.click();
	const dialog = page.getByRole('dialog', { name: /New task/ });
	await dialog.getByLabel('Title').fill('Check the attachment preview');
	await dialog.getByLabel('Accountable team').selectOption('platform');
	await dialog.getByLabel('Attach files').setInputFiles({
		name: 'evidence.png',
		mimeType: 'image/png',
		buffer: evidenceImage
	});
	await expect(dialog.getByTestId('staged-attachment')).toHaveAttribute('data-status', 'ready');
	const preview = dialog.getByRole('img', { name: 'evidence.png' });
	await expect(preview).toHaveJSProperty('naturalWidth', 1);

	await dialog.getByRole('button', { name: 'Create task' }).click();
	await expect(dialog.getByRole('button', { name: 'Retry save' })).toBeVisible();
	await dialog.getByRole('button', { name: 'Cancel' }).click();
	await expect(dialog).toBeHidden();
	await newTask.click();
	await expect(preview).toHaveJSProperty('naturalWidth', 1);
	await dialog.getByRole('button', { name: 'Cancel' }).click();
	await page.getByRole('link', { name: 'Lumen Labs home' }).click();
	await expect(page).toHaveURL(/\/home$/);
	await page.getByRole('link', { name: 'Work', exact: true }).click();
	await expect(page).toHaveURL(/\/work$/);
	await newTask.click();
	await expect(dialog.getByLabel('Title')).toHaveValue('Check the attachment preview');
	await expect(dialog.getByLabel('Title')).toBeDisabled();
	await expect(preview).toHaveJSProperty('naturalWidth', 1);
	await dialog.getByRole('button', { name: 'Discard attempt' }).click();
	const discard = page.getByRole('dialog', { name: 'Discard this save attempt?' });
	await discard.getByRole('button', { name: 'Cancel' }).click();
	await expect(discard).toBeHidden();
	await dialog.getByRole('button', { name: 'Retry save' }).click();
	await expect(dialog).toBeHidden();
	await expect(page.getByText('Task T-A60 saved.', { exact: true })).toBeVisible();
});

test('TASK-98.5: save a checklist with a Work create that stays in capture', async ({ page }) => {
	await open(page);
	await page.getByRole('button', { name: 'New task' }).click();
	const dialog = page.getByRole('dialog', { name: /New task/ });
	await dialog.getByLabel('Title').fill('Review the release checklist');
	await dialog.getByLabel('Accountable team').selectOption('platform');
	await dialog.getByLabel('Acceptance criteria (optional)').fill('Confirm the attached steps');
	await dialog.getByRole('button', { name: 'Create task' }).click();
	await expect(dialog).toBeHidden();
	await expect(page.getByText('Task T-A60 saved.', { exact: true })).toBeVisible();

	await visit(page, '/work/T-A60');
	await expect(page.getByTestId('checklist-section')).toContainText('Confirm the attached steps');
});

test('TASK-374: closing a task by keyboard moves focus to the task title', async ({ page }) => {
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await open(page, '/work/T-A40');
	const statusSelect = page.getByTestId('detail-status-select');
	await statusSelect.focus();
	await statusSelect.selectOption('cancelled');
	const closeDialog = page.getByRole('dialog', { name: 'Close T-A40' });
	await closeDialog.getByRole('button', { name: 'Close item' }).focus();
	await page.keyboard.press('Enter');
	await expect(closeDialog).toBeHidden();
	await expect(statusSelect).toHaveCount(0);
	await expect(page.locator('#work-detail-heading')).toBeFocused();
	expect(errors).toEqual([]);
});

test('TASK-371: label a task on create, then add and remove labels by keyboard', async ({
	page
}) => {
	const pageErrors: string[] = [];
	page.on('pageerror', (e) => pageErrors.push(e.message));
	await open(page);
	await page.getByRole('button', { name: 'New task' }).click();
	const dialog = page.getByRole('dialog', { name: /New task/ });
	await dialog.getByLabel('Title').fill('Route a turn by label');
	await dialog.getByLabel('Accountable team').selectOption('platform');
	await dialog.getByLabel('Labels (optional)').fill('Backend, effort:high');
	await dialog.getByRole('button', { name: 'Create task' }).click();
	await expect(dialog).toBeHidden();

	await visit(page, '/work/T-A60');
	const labels = page.getByTestId('task-labels');
	const chips = labels.getByRole('list', { name: 'Labels' }).getByRole('listitem');
	await expect(chips).toHaveText(['backend', 'effort:high']);

	await labels.getByLabel('Add labels').fill('model:gpt-5');
	await labels.getByLabel('Add labels').press('Enter');
	await expect(chips).toHaveText(['backend', 'effort:high', 'model:gpt-5']);
	await expect(labels.getByLabel('Add labels')).toHaveValue('');
	await expect(labels.getByRole('button', { name: 'Add', exact: true })).toBeVisible();

	const removeBackend = labels.getByRole('button', { name: 'Remove label backend' });
	await removeBackend.focus();
	await page.keyboard.press('Enter');
	await expect(chips).toHaveText(['effort:high', 'model:gpt-5']);
	// Focus moves to the chip that took the removed one's place.
	await expect(labels.getByRole('button', { name: 'Remove label effort:high' })).toBeFocused();

	await page.reload();
	await expect(chips).toHaveText(['effort:high', 'model:gpt-5']);
	expect(pageErrors).toEqual([]);
});

test('TASK-98.5: preserve the unconfirmed checklist step and only offer unsent steps to copy', async ({
	page
}) => {
	await open(page);
	await page.evaluate(async () => {
		const path = '/e2e/fakes/modules/workitems.ts';
		const { workItemsApi } = (await import(path)) as typeof import('./fakes/modules/workitems');
		const addSteps = workItemsApi.addSteps;
		workItemsApi.addSteps = async (orgId, taskId, texts) => {
			for (const text of texts) {
				await addSteps(orgId, taskId, [text]);
				if (text === 'Check the reply') throw new Error('Checklist response lost');
			}
		};
	});

	await page.getByRole('button', { name: 'New task' }).click();
	const create = page.getByRole('dialog', { name: /New task/ });
	await create.getByLabel('Title').fill('Check partial capture');
	await create.getByLabel('Accountable team').selectOption('platform');
	const steps = create.getByLabel('Acceptance criteria (optional)');
	for (const text of ['Verify the saved step', 'Check the reply', 'Save the remaining step']) {
		await steps.fill(text);
		await steps.press('Enter');
	}
	await create.getByRole('button', { name: 'Create task' }).press('Enter');
	const recovery = page.getByRole('dialog', { name: 'Checklist for T-A60' });
	await expect(recovery.getByText('Check the reply', { exact: true })).toBeVisible();
	await expect(recovery.getByRole('textbox', { name: 'Unsaved checklist steps' })).toHaveValue(
		'Save the remaining step'
	);
	await expect(recovery.getByText('Verify the saved step', { exact: true })).toHaveCount(0);
	await recovery.getByRole('link', { name: 'Open T-A60' }).click();
	const checklist = page.getByTestId('checklist-section');
	await expect(checklist.getByText('Verify the saved step', { exact: true })).toHaveCount(1);
	await expect(checklist.getByText('Check the reply', { exact: true })).toHaveCount(1);
	await expect(checklist.getByText('Save the remaining step', { exact: true })).toHaveCount(0);
});

test('TASK-98.5: edit a definitively refused checklist step before adding it', async ({ page }) => {
	await open(page);
	const invalid = 'x'.repeat(201);
	await page.evaluate(async (invalidText) => {
		const fakePath = '/e2e/fakes/modules/workitems.ts';
		const httpPath = '/src/lib/modules/workitems/http-api.ts';
		const { workItemsApi } = (await import(fakePath)) as typeof import('./fakes/modules/workitems');
		const { createHttpWorkItemsApi } = (await import(
			httpPath
		)) as typeof import('../src/lib/modules/workitems/http-api');
		const addSteps = workItemsApi.addSteps;
		const unexpected = async () => {
			throw new Error('Unexpected Work checklist read');
		};
		const refused = createHttpWorkItemsApi({
			http: {
				read: unexpected,
				submit: async () => ({
					status: 413,
					body: {
						error: { code: 'too_large', message: 'checklist step text exceeds 200 characters' }
					}
				})
			},
			orgApi: { view: unexpected },
			viewerContext: () => undefined
		});
		workItemsApi.addSteps = (orgId, taskId, texts) =>
			texts.includes(invalidText)
				? refused.addSteps(orgId, taskId, texts)
				: addSteps(orgId, taskId, texts);
	}, invalid);
	const newTask = page.getByRole('button', { name: 'New task' });
	await newTask.click();
	const capture = page.getByRole('dialog', { name: /New task/ });
	await capture.getByLabel('Title').fill('Review the refused step');
	await capture.getByLabel('Accountable team').selectOption('platform');
	await capture.getByLabel('Acceptance criteria (optional)').fill(invalid);
	await capture.getByRole('button', { name: 'Create task' }).press('Enter');
	const recovery = page.getByRole('dialog', { name: 'Checklist for T-A60' });
	await expect(
		recovery.getByText('checklist step text exceeds 200 characters', { exact: true })
	).toBeVisible();
	await expect(recovery.getByText('Unconfirmed checklist step', { exact: true })).toHaveCount(0);
	const rejected = recovery.getByRole('textbox', { name: 'Rejected checklist step' });
	await expect(rejected).toHaveValue(invalid);
	await rejected.fill('Use a shorter step');
	await recovery.getByText('Close', { exact: true }).click();
	await newTask.click();
	await expect(rejected).toHaveValue('Use a shorter step');
	await recovery.getByRole('link', { name: 'Open T-A60' }).click();
	const add = page.getByRole('textbox', { name: 'Add step', exact: true });
	await add.fill('Use a shorter step');
	await add.press('Enter');
	await expect(
		page.getByTestId('checklist-section').getByText('Use a shorter step', { exact: true })
	).toHaveCount(1);
});

test('TASK-98.5: add recovered checklist steps on the saved request', async ({ page }) => {
	await open(page);
	await page.evaluate(async () => {
		const path = '/e2e/fakes/modules/workitems.ts';
		const { workItemsApi } = (await import(path)) as typeof import('./fakes/modules/workitems');
		const addSteps = workItemsApi.addSteps;
		workItemsApi.addSteps = (orgId, taskId, texts) => {
			if (texts.includes('Review the unknown step')) throw new Error('Checklist response lost');
			return addSteps(orgId, taskId, texts);
		};
	});
	await page.getByRole('tab', { name: /^Requests/ }).click();
	await page.getByRole('button', { name: 'New request', exact: true }).click();
	const capture = page.getByRole('dialog', { name: /New request/ });
	await capture.getByLabel('Title').fill('Recover steps on a saved request');
	await capture.getByLabel('Accountable team').selectOption('platform');
	const steps = capture.getByLabel('Acceptance criteria (optional)');
	await steps.fill('Review the unknown step');
	await steps.press('Enter');
	await steps.fill('Add only the unsent request step');
	await capture.getByRole('button', { name: 'Save request', exact: true }).press('Enter');
	const recovery = page.getByRole('dialog', { name: 'Checklist for T-A60' });
	await expect(recovery.getByRole('textbox', { name: 'Unsaved checklist steps' })).toHaveValue(
		'Add only the unsent request step'
	);
	await recovery.getByRole('link', { name: 'Open T-A60' }).click();
	await expect(
		page.getByRole('heading', { name: /Recover steps on a saved request/ })
	).toBeVisible();
	const add = page.getByRole('textbox', { name: 'Add step', exact: true });
	await expect(add).toBeVisible();
	await add.fill('Add only the unsent request step');
	await add.press('Enter');
	await expect(
		page
			.getByTestId('checklist-section')
			.getByText('Add only the unsent request step', { exact: true })
	).toHaveCount(1);
});

test('TASK-98.5: retry an unconfirmed text-only create with its original operation', async ({
	page
}) => {
	await open(page, '/work?mock=create-unavailable');
	await page.getByRole('button', { name: 'New task' }).click();
	const dialog = page.getByRole('dialog', { name: /New task/ });
	await dialog.getByLabel('Title').fill('Confirm once after a lost response');
	await dialog.getByLabel('Accountable team').selectOption('platform');
	await dialog.getByRole('button', { name: 'Create task' }).click();

	const retry = dialog.getByRole('button', { name: 'Retry save' });
	await expect(retry).toBeVisible();
	await expect(dialog.getByLabel('Title')).toBeDisabled();
	await retry.click();
	await expect(dialog).toBeHidden();
	await expect(page.getByText('Task T-A60 saved.', { exact: true })).toBeVisible();
});

test('TASK-98.5: retry the same shared comment and release its offscreen image', async ({
	page
}) => {
	await open(page, '/work/T-A40?mock=comment-unavailable');
	const discussion = page.getByTestId('discussion-section');
	const input = discussion.getByLabel('Add a shared comment');
	await input.fill('Confirm the original comment once');
	await discussion.getByLabel('Attach files').setInputFiles({
		name: 'review-evidence.png',
		mimeType: 'image/png',
		buffer: evidenceImage
	});
	await expect(discussion.getByTestId('staged-attachment')).toHaveAttribute('data-status', 'ready');
	await discussion.getByRole('button', { name: 'Post shared comment', exact: true }).click();

	const retry = discussion.getByRole('button', { name: 'Retry comment' });
	await expect(retry).toBeVisible();
	await expect(input).toBeDisabled();
	await expect(discussion.getByRole('button', { name: 'Start a new comment' })).toBeVisible();
	await page.getByRole('textbox', { name: 'Add step', exact: true }).fill('Refresh the work item');
	await page.getByRole('button', { name: 'Add step', exact: true }).click();
	await expect(page.getByRole('heading', { name: "Couldn't load this work item" })).toBeVisible();
	await expect(discussion).toHaveCount(0);
	await page.getByRole('button', { name: 'Retry', exact: true }).click();
	await expect(retry).toBeVisible();
	await expect(input).toHaveValue('Confirm the original comment once');
	await shot(page, 'work-comment-retry-after-refresh', { context: discussion });
	await retry.click();
	const comments = discussion.getByTestId('shared-comments');
	await expect(
		comments.getByText('Confirm the original comment once', { exact: true })
	).toHaveCount(1);

	const image = comments.getByTestId('attachment-image');
	await image.scrollIntoViewIfNeeded();
	await expect(image).toHaveAttribute('data-status', 'ready');
	await page.getByRole('heading', { name: /Split the checkout service/ }).scrollIntoViewIfNeeded();
	await expect(image).toHaveAttribute('data-status', 'loading');
});

type CommentCalls = Parameters<typeof import('./fakes/modules/workitems').workItemsApi.comment>[];

test('TASK-98.5: retry the exact shared comment after leaving its task', async ({ page }) => {
	await open(page, '/work/T-A40');
	await page.evaluate(async () => {
		const path = '/e2e/fakes/modules/workitems.ts';
		const { workItemsApi } = (await import(path)) as typeof import('./fakes/modules/workitems');
		const comment = workItemsApi.comment;
		const calls: CommentCalls = [];
		(window as typeof window & { __commentCalls: CommentCalls }).__commentCalls = calls;
		workItemsApi.comment = async (...args) => {
			calls.push(structuredClone(args));
			await comment(...args);
			if (calls.length === 1)
				throw { source: 'api', code: 'unavailable', message: 'Comment response lost.' };
		};
	});
	const discussion = page.getByTestId('discussion-section');
	await discussion
		.getByLabel('Add a shared comment')
		.fill('Keep the original comment across routes');
	await discussion.getByLabel('Attach files').setInputFiles({
		name: 'navigation-evidence.png',
		mimeType: 'image/png',
		buffer: evidenceImage
	});
	await expect(discussion.getByTestId('staged-attachment')).toHaveAttribute('data-status', 'ready');
	await discussion.getByRole('button', { name: 'Post shared comment', exact: true }).click();
	const retry = discussion.getByRole('button', { name: 'Retry comment' });
	await expect(retry).toBeVisible();

	await page.getByRole('link', { name: 'Lumen Labs home' }).click();
	await expect(page).toHaveURL(/\/home$/);
	await page.getByRole('link', { name: 'Work', exact: true }).click();
	await expect(page).toHaveURL(/\/work$/);
	await page.getByRole('tab', { name: /^Tasks/ }).click();
	await selectSavedFilter(page, 'all');
	await page
		.getByRole('link', { name: /Split the checkout service/ })
		.first()
		.click();
	await page.getByRole('link', { name: 'Open full page for T-A40' }).click();
	await expect(page).toHaveURL(/\/work\/T-A40$/);
	expect(
		await page.evaluate(
			() => (window as typeof window & { __commentCalls?: CommentCalls }).__commentCalls?.length
		)
	).toBe(1);
	await expect(retry).toBeVisible();
	await expect(discussion.getByLabel('Add a shared comment')).toHaveValue(
		'Keep the original comment across routes'
	);
	await retry.click();
	await expect(retry).toHaveCount(0);
	const calls = await page.evaluate(
		() => (window as typeof window & { __commentCalls: CommentCalls }).__commentCalls
	);
	expect(calls).toHaveLength(2);
	expect(calls[1]).toEqual(calls[0]);
	expect(calls[0][3]?.attachmentIds).toHaveLength(1);
	const comments = discussion.getByTestId('shared-comments');
	await expect(
		comments.getByText('Keep the original comment across routes', { exact: true })
	).toHaveCount(1);
	await expect(comments.getByTestId('attachment-image')).toHaveCount(1);
});

test('TASK-98.5: reopen and retry the same comment on a matching bug', async ({ page }) => {
	await open(page, '/work?mock=add-existing-unavailable');
	async function openComposer() {
		await page.keyboard.press('ControlOrMeta+k');
		await page.getByRole('option', { name: /^New task\b/ }).click();
	}
	await openComposer();
	await page
		.getByRole('dialog', { name: /New task/ })
		.getByText('Bug', { exact: true })
		.click();
	const dialog = page.getByRole('dialog', { name: /Report a bug/ });
	const title = dialog.getByLabel('Title');
	const report = 'Pay button clips on phone';
	await title.fill(report);
	await dialog.getByLabel('Attach files').setInputFiles({
		name: 'matching-bug.png',
		mimeType: 'image/png',
		buffer: evidenceImage
	});
	const preview = dialog.getByRole('img', { name: 'matching-bug.png' });
	await expect(preview).toHaveJSProperty('naturalWidth', 1);
	const match = dialog
		.getByTestId('similar-items')
		.getByRole('listitem')
		.filter({ hasText: 'T-A42' });
	await match.getByRole('button', { name: 'This is the same bug' }).click();

	const retry = dialog.getByRole('button', { name: 'Retry save' });
	await expect(retry).toBeVisible();
	await expect(title).toBeDisabled();
	await dialog.getByRole('button', { name: 'Cancel' }).click();
	await expect(dialog).toBeHidden();
	await openComposer();
	await expect(preview).toHaveJSProperty('naturalWidth', 1);
	await shot(page, 'work-retry-existing-comment', { context: dialog });
	await retry.click();
	await expect(dialog).toBeHidden();
	await expect(page).toHaveURL(/\/work\/T-A42/);
	const comments = page.getByTestId('shared-comments');
	await expect(comments.getByText(report, { exact: true })).toHaveCount(1);
	await expect(comments.getByTestId('attachment-image')).toHaveCount(1);
});

type AddToExistingArgs = Parameters<
	typeof import('./fakes/modules/workitems').workItemsApi.addToExisting
>;
type HeldDuplicateReport = {
	ready: Promise<void>;
	release: () => void;
	calls: AddToExistingArgs[];
};

test('TASK-98.5: keep a pending duplicate report locked across queue navigation and replay it once', async ({
	page
}) => {
	await open(page, '/work?mock=add-existing-unavailable');
	await page.evaluate(async () => {
		const path = '/e2e/fakes/modules/workitems.ts';
		const { workItemsApi } = (await import(path)) as typeof import('./fakes/modules/workitems');
		const add = workItemsApi.addToExisting;
		const ready = Promise.withResolvers<void>();
		const gate = Promise.withResolvers<void>();
		const hold: HeldDuplicateReport = { ready: ready.promise, release: gate.resolve, calls: [] };
		(window as typeof window & { __heldReport: HeldDuplicateReport }).__heldReport = hold;
		workItemsApi.addToExisting = async (...args) => {
			hold.calls.push(structuredClone(args));
			if (hold.calls.length > 1) return add(...args);
			try {
				return await add(...args);
			} finally {
				ready.resolve();
				await gate.promise;
			}
		};
	});

	async function reportBug() {
		await page
			.getByRole('tablist', { name: 'Work', exact: true })
			.getByRole('tab', { name: /^Bugs/ })
			.click();
		await page.getByRole('button', { name: 'Report bug', exact: true }).click();
	}

	await reportBug();
	const dialog = page.getByRole('dialog', { name: /Report a bug/ });
	const report = 'Pay button clips on phone';
	await dialog.getByLabel('Title').fill(report);
	await dialog.getByLabel('Attach files').setInputFiles({
		name: 'pending-report.png',
		mimeType: 'image/png',
		buffer: evidenceImage
	});
	const preview = dialog.getByRole('img', { name: 'pending-report.png' });
	await expect(preview).toHaveJSProperty('naturalWidth', 1);
	await dialog
		.getByTestId('similar-items')
		.getByRole('listitem')
		.filter({ hasText: 'T-A42' })
		.getByRole('button', { name: 'This is the same bug' })
		.click();
	await page.evaluate(
		() => (window as typeof window & { __heldReport: HeldDuplicateReport }).__heldReport.ready
	);
	await page
		.getByRole('link', { name: 'Lumen Labs home', includeHidden: true })
		.evaluate((link) => (link as HTMLAnchorElement).click());
	await expect(page).toHaveURL(/\/home$/);
	await page.getByRole('link', { name: 'Work', exact: true }).click();
	await reportBug();

	await expect(dialog.getByLabel('Title')).toHaveValue(report);
	await expect(dialog.getByLabel('Title')).toBeDisabled();
	await expect(dialog.getByRole('button', { name: 'Retry save' })).toHaveCount(0);
	await expect(preview).toHaveJSProperty('naturalWidth', 1);
	await page.evaluate(() =>
		(window as typeof window & { __heldReport: HeldDuplicateReport }).__heldReport.release()
	);
	await dialog.getByRole('button', { name: 'Retry save' }).click();
	await expect(page).toHaveURL(/\/work\/T-A42/);

	const calls = await page.evaluate(
		() => (window as typeof window & { __heldReport: HeldDuplicateReport }).__heldReport.calls
	);
	expect(calls).toHaveLength(2);
	expect(calls[1]).toEqual(calls[0]);
	expect(calls[0][2].attachmentIds).toHaveLength(1);
	const comments = page.getByTestId('shared-comments');
	await expect(comments.getByText(report, { exact: true })).toHaveCount(1);
	await expect(comments.getByTestId('attachment-image')).toHaveCount(1);
});

test('TASK-98.5: switching organizations while away clears the parked Work capture', async ({
	page
}) => {
	await open(page, '/work?mock=create-unavailable');
	const newTask = page.getByRole('button', { name: 'New task' });
	await newTask.click();
	const capture = page.getByRole('dialog', { name: /New task/ });
	await capture.getByLabel('Title').fill('Lumen-only pending capture');
	await capture.getByLabel('Accountable team').selectOption('platform');
	await capture.getByRole('button', { name: 'Create task' }).click();
	await expect(capture.getByRole('button', { name: 'Retry save' })).toBeVisible();
	await capture.getByRole('button', { name: 'Cancel' }).click();
	await page.getByRole('link', { name: 'Lumen Labs home' }).click();
	await expect(page).toHaveURL(/\/home$/);

	for (const name of ['Northwind Labs', 'Lumen Labs']) {
		await page.getByTestId('org-switcher').click();
		await page.getByRole('menuitem', { name: new RegExp(name) }).press('Enter');
		await expect(page.getByRole('link', { name: `${name} home` })).toBeVisible();
	}
	await page.getByRole('link', { name: 'Work', exact: true }).click();
	await newTask.click();
	await expect(capture.getByLabel('Title')).toHaveValue('');
	await expect(capture.getByLabel('Title')).toBeEditable();
	await expect(capture.getByRole('button', { name: 'Retry save' })).toHaveCount(0);
});

test('TASK-98.5: switching organizations clears the global Work capture attempt', async ({
	page
}) => {
	await open(page, '/work?mock=create-unavailable');
	async function openGlobalTask() {
		await page.keyboard.press('ControlOrMeta+k');
		await page.getByRole('option', { name: /^New task\b/ }).click();
	}

	await openGlobalTask();
	const capture = page.getByRole('dialog', { name: /New task/ });
	await capture.getByLabel('Title').fill('Original organization draft');
	await capture.getByLabel('Accountable team').selectOption('platform');
	await capture.getByRole('button', { name: 'Create task' }).click();
	await expect(capture.getByRole('button', { name: 'Retry save' })).toBeVisible();
	await capture.getByRole('button', { name: 'Cancel' }).click();
	await expect(capture).toBeHidden();

	await page.getByTestId('org-switcher').click();
	await page.getByRole('menuitem', { name: /Northwind Labs/ }).click();
	await expect(page.getByRole('link', { name: 'Northwind Labs home' })).toBeVisible();
	await openGlobalTask();

	await expect(capture.getByLabel('Title')).toBeEditable();
	await expect(capture.getByLabel('Title')).toHaveValue('');
	await expect(capture.getByRole('button', { name: 'Retry save' })).toHaveCount(0);
});

type HeldCapture = { ready: Promise<void>; release: () => void; stepWrites: number };

test('TASK-98.5: preserve unsaved checklist steps when Work create finishes away from capture', async ({
	page,
	context,
	browserName
}) => {
	if (browserName === 'chromium') {
		await context.grantPermissions(['clipboard-read', 'clipboard-write']);
	} else {
		// Playwright cannot grant clipboard permissions in native WebKit.
		await page.addInitScript(() => {
			let clipboardText = '';
			Object.defineProperty(navigator, 'clipboard', {
				value: {
					async writeText(text: string) {
						clipboardText = text;
					},
					async readText() {
						return clipboardText;
					}
				}
			});
		});
	}
	await open(page);
	await page.evaluate(async () => {
		const path = '/e2e/fakes/modules/workitems.ts';
		const { workItemsApi } = (await import(path)) as typeof import('./fakes/modules/workitems');
		const create = workItemsApi.create;
		const addSteps = workItemsApi.addSteps;
		const ready = Promise.withResolvers<void>();
		const gate = Promise.withResolvers<void>();
		const capture = { ready: ready.promise, release: gate.resolve, stepWrites: 0 };
		(window as typeof window & { __heldCapture: HeldCapture }).__heldCapture = capture;
		workItemsApi.create = async (...args) => {
			const created = await create(...args);
			ready.resolve();
			await gate.promise;
			return created;
		};
		workItemsApi.addSteps = (...args) => {
			capture.stepWrites++;
			return addSteps(...args);
		};
	});
	const newTask = page.getByRole('button', { name: 'New task' });
	await newTask.click();
	const dialog = page.getByRole('dialog', { name: /New task/ });
	await dialog.getByLabel('Title').fill('A save that finishes after leaving');
	await dialog.getByLabel('Accountable team').selectOption('platform');
	await dialog
		.getByLabel('Acceptance criteria (optional)')
		.fill('Write only while capture is open');
	await dialog.getByRole('button', { name: 'Create task' }).click();
	await page.evaluate(
		() => (window as typeof window & { __heldCapture: HeldCapture }).__heldCapture.ready
	);

	await page
		.getByRole('link', { name: 'Lumen Labs home', includeHidden: true })
		.evaluate((link) => (link as HTMLAnchorElement).click());
	await expect(page).toHaveURL(/\/home$/);
	await expect(dialog).toBeHidden();

	const stepWrites = await page.evaluate(async () => {
		const capture = (window as typeof window & { __heldCapture: HeldCapture }).__heldCapture;
		capture.release();
		await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
		return capture.stepWrites;
	});
	expect(stepWrites).toBe(0);
	await expect(page.getByText(/Task T-A\d+ saved\./)).toHaveCount(0);

	await page.getByRole('link', { name: 'Work', exact: true }).click();
	await newTask.click();
	const recovered = page.getByRole('dialog', { name: 'Checklist for T-A60' });
	await expect(
		recovered.getByRole('status').filter({ hasText: 'T-A60 was created' })
	).toBeVisible();
	const unsaved = recovered.getByRole('textbox', { name: 'Unsaved checklist steps' });
	await expect(unsaved).toHaveValue('Write only while capture is open');
	await expect(recovered.getByRole('button', { name: /^Create|Retry save/ })).toHaveCount(0);
	await shot(page, 'work-checklist-recovery');
	await recovered.getByRole('button', { name: 'Copy steps' }).click();
	expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
		'Write only while capture is open'
	);
	await recovered.getByRole('link', { name: 'Open T-A60' }).click();
	await expect(page).toHaveURL(/\/work\/T-A60$/);
	await expect(
		page.getByRole('heading', { name: /A save that finishes after leaving/ })
	).toBeVisible();
	expect(
		await page.evaluate(
			() => (window as typeof window & { __heldCapture: HeldCapture }).__heldCapture.stepWrites
		)
	).toBe(0);
	const add = page.getByRole('textbox', { name: 'Add step', exact: true });
	await add.fill('Write only while capture is open');
	await add.press('Enter');
	await expect(page.getByText('Write only while capture is open', { exact: true })).toBeVisible();
	expect(
		await page.evaluate(
			() => (window as typeof window & { __heldCapture: HeldCapture }).__heldCapture.stepWrites
		)
	).toBe(1);
});

async function selectSavedFilter(page: Page, id: string) {
	await page.getByTestId('work-filter-btn').click();
	await page.getByTestId('saved-filters').locator(`[data-filter="${id}"]`).click();
}

async function noSidewaysScroll(page: Page) {
	expect(
		await page.evaluate(
			() => document.documentElement.scrollWidth - document.documentElement.clientWidth
		)
	).toBeLessThanOrEqual(0);
}

test(
	'WORK-1/2/11: /work defaults to Needs me with Inbox links, switches Show views, board/list, saved filters, and bug grouping',
	{ tag: '@journey' },
	async ({ page }) => {
		await open(page);
		await expect(page).toHaveTitle('Work · Agentic Org');
		await expect(page.getByTestId('show-menu')).toHaveAttribute('data-value', 'needs_me');
		await expect(page.getByTestId('needs-me-list')).toBeVisible();
		await expect(page.getByTestId('needs-me-inbox-link').first()).toHaveAttribute(
			'href',
			/\/inbox\?item=/
		);
		await shot(page, 'work-needs-me');

		// Switch to Show: By project (?view=by_project) and verify projectless items show "No project".
		await page.getByTestId('show-menu').click();
		await page.locator('[data-show-option="by_project"]').click();
		await expect(page).toHaveURL(/view=by_project/);
		await expect(
			page.getByTestId('work-group-heading').filter({ hasText: 'No project' })
		).toBeVisible();

		// Switch to Tasks tab -> Show switches to Mine and renders the 4-column board.
		await page
			.getByRole('tablist', { name: 'Work', exact: true })
			.getByRole('tab', { name: /^Tasks/ })
			.click();
		await expect(page.getByTestId('work-board')).toBeVisible();
		await expect(page.getByTestId('board-column')).toHaveCount(4);

		// Saved filter All shows every task across projects, including Done history popover (7d / 30d / All done).
		await selectSavedFilter(page, 'all');
		const toggleDone = page.getByTestId('toggle-all-done');
		await expect(toggleDone).toContainText('Last 7 days');
		await toggleDone.click();
		await page.getByRole('menuitem', { name: 'All done' }).click();
		await expect(page.locator('[data-testid=work-card][data-ref=T-A29]')).toBeVisible();

		// Move a card via ⋯ Move to menu and verify live announcement (TSK-2).
		const card = page.locator('[data-testid=work-card][data-ref=T-A40]');
		await card.getByRole('button', { name: 'Actions for Task T-A40' }).click();
		await page.getByRole('menuitem', { name: 'To do', exact: true }).click();
		await expect(page.getByTestId('board-live-region')).toContainText('Moved Task T-A40 to To do.');
		await expect(
			page.locator('[data-testid=board-column][data-status=todo]').locator('[data-ref=T-A40]')
		).toBeVisible();

		// Keyboard Alt+ArrowRight moves card back to In progress (TSK-2).
		const movedCard = page.locator('[data-testid=work-card][data-ref=T-A40]');
		await movedCard.focus();
		await page.keyboard.press('Alt+ArrowRight');
		await expect(
			page
				.locator('[data-testid=board-column][data-status=in_progress]')
				.locator('[data-ref=T-A40]')
		).toBeVisible();

		// Switch to Bugs tab: grouped by Assigned team with Unassigned team and severity counts incl. not set (BUG-10/11).
		await page
			.getByRole('tablist', { name: 'Work', exact: true })
			.getByRole('tab', { name: /^Bugs/ })
			.click();
		await selectSavedFilter(page, 'all');
		await expect(
			page.getByTestId('work-group-heading').filter({ hasText: 'Unassigned team' })
		).toBeVisible();
		await expect(page.getByTestId('group-severity-counts').first()).toContainText(
			/not set|major|critical/
		);
		await shot(page, 'work-bugs-list');

		// Switch to Requests tab and filter No project to verify projectless team-only request T-B17 (RQS-7/14/15).
		await page
			.getByRole('tablist', { name: 'Work', exact: true })
			.getByRole('tab', { name: /^Requests/ })
			.click();
		await selectSavedFilter(page, 'all');
		await page.getByTestId('work-filter-btn').click();
		await page.getByRole('menuitem', { name: /^Project/ }).hover();
		await page.getByRole('menuitemradio', { name: 'No project', exact: true }).click();
		await expect(page.locator('[data-testid=work-row][data-ref=T-B17]')).toBeVisible();
		await expect(page.locator('[data-testid=work-row][data-ref=T-B17]')).toContainText(
			'No project'
		);
	}
);

test('TASK page (/work/T-A40): fields, checklist, shared vs private notes, output, why, unknown activity, assignment conflict', async ({
	page
}) => {
	await open(page, '/work/T-A40');
	await expect(page).toHaveTitle('T-A40 Split the checkout service · Work · Agentic Org');
	await expect(page.getByTestId('immutable-reporter')).toContainText('Avery Stone');
	await expect(page.getByTestId('repository-evidence')).toContainText('sam/split-checkout');
	await expect(page.getByTestId('output-section')).toContainText('No outcome recorded.');
	await expect(page.getByTestId('activity-events')).toContainText('Unknown change');
	await expect(page.getByTestId('task-time')).toContainText("working time isn't tracked yet");
	await shot(page, 'work-task-detail');

	// Checklist: add step inline, mark required, reorder (CHK-2/3/4/7).
	const stepInput = page.getByPlaceholder(/\+ Add step/);
	await stepInput.fill('Confirm rollback safety');
	await page.getByRole('button', { name: 'Add step' }).click();
	await expect(page.getByTestId('checklist-items')).toContainText('Confirm rollback safety');
	const addedStep = page
		.getByTestId('checklist-step')
		.filter({ hasText: 'Confirm rollback safety' });
	await addedStep.getByRole('button', { name: 'Mark required' }).click();
	await expect(addedStep.getByTestId('step-required-badge')).toContainText('Required');

	// Why block: link a document.
	await page.getByRole('button', { name: 'Link document…' }).click();
	await page.getByLabel('Choose document to link').selectOption('doc-adr-31');
	await page.getByRole('button', { name: 'Link', exact: true }).click();
	await expect(page.getByTestId('why-section')).toContainText('ADR-0031');

	// Discussion: post shared comment, switch to Private notes, add & publish copy keeping private note.
	await page.getByLabel('Add a shared comment').fill('Looks good to ship.');
	await page.getByRole('button', { name: 'Post shared comment' }).click();
	await expect(page.getByTestId('shared-comments')).toContainText('Looks good to ship.');

	await page.getByRole('tab', { name: 'Private notes' }).click();
	await expect(page.getByTestId('private-notes-list')).toContainText('Read-only');
	await page.getByLabel(/Add a private note/).fill('Personal reminder before launch');
	await page.getByRole('button', { name: 'Save private note' }).click();
	await expect(page.getByTestId('private-notes-list')).toContainText(
		'Personal reminder before launch'
	);

	const myNote = page
		.getByTestId('private-note')
		.filter({ hasText: 'Personal reminder before launch' });
	// Regression: Cancel on Publish dialog clears target so dialog reopens cleanly.
	await myNote.getByRole('button', { name: 'Publish as shared comment…' }).click();
	const publishDialog = page.getByRole('dialog', { name: 'Publish note as a shared comment?' });
	await expect(publishDialog).toBeVisible();
	await publishDialog.getByRole('button', { name: 'Cancel' }).click();
	await expect(publishDialog).toBeHidden();
	await myNote.getByRole('button', { name: 'Publish as shared comment…' }).click();
	await expect(publishDialog).toBeVisible();
	await publishDialog.getByRole('button', { name: 'Publish shared comment' }).click();
	await expect(page.getByTestId('private-notes-list')).toContainText(
		'Personal reminder before launch'
	);

	// Regression: Status select Cancelled… pre-selects Cancelled and resets select on Cancel.
	const statusSelect = page.getByTestId('detail-status-select');
	const initialStatus = await statusSelect.inputValue();
	await statusSelect.selectOption('cancelled');
	const cancelCloseDialog = page.getByRole('dialog', { name: 'Close T-A40' });
	await expect(cancelCloseDialog.getByLabel('Close as')).toHaveValue('cancelled');
	await cancelCloseDialog.getByRole('button', { name: 'Cancel' }).click();
	await expect(cancelCloseDialog).toBeHidden();
	await expect(statusSelect).toHaveValue(initialStatus);

	// Assignment pair conflict (?mock=conflict): shows current vs desired and retries cleanly (TRI-6).
	await visit(page, '/work/T-A40?mock=conflict');
	await page.getByLabel('Assigned team').selectOption('design');
	await page.getByLabel('Assignee').selectOption('juno');
	await page.getByRole('button', { name: 'Save assignment' }).click();
	await expect(page.getByTestId('assignment-conflict')).toContainText(
		'Assignment changed by Avery Stone'
	);
	await page.getByRole('button', { name: /Retry at rev/ }).click();
	await expect(page.getByTestId('assignment-conflict')).toHaveCount(0);
});

test('BUG page (/work/T-A42): provenance, triage, create fix task, verify still happens, close & reopen', async ({
	page
}) => {
	await open(page, '/work/T-A42');
	await expect(page).toHaveTitle(/T-A42 Pay button wraps under the total at 320 px/);
	await expect(page.getByTestId('reported-provenance')).toContainText('severity Minor');
	await expect(page.getByTestId('bug-fixed-evidence')).toContainText(
		'Marked as fixed by Noor Haddad'
	);

	// Verify fix -> Still happens requires note, reopens and increments reopenCount (FIX-4/5).
	await page.getByRole('button', { name: 'Verify fix…' }).click();
	const verifyDialog = page.getByRole('dialog', { name: /Verify fix for T-A42/ });
	await verifyDialog.getByText('Still happens', { exact: true }).click();
	await verifyDialog.getByRole('button', { name: 'Reopen bug' }).click();
	await expect(verifyDialog.getByRole('alert')).toContainText('Explain what still happens');
	await verifyDialog.getByLabel(/What still happens/).fill('Still clips on iOS Safari.');
	await verifyDialog.getByRole('button', { name: 'Reopen bug' }).click();
	await expect(page.getByTestId('reopen-count')).toContainText('Reopened 1');

	// Close as Duplicate rejects self-link, then accepts T-A45 (FIX-7).
	await page.getByRole('button', { name: 'Close as…' }).click();
	const closeDialog = page.getByRole('dialog', { name: 'Close T-A42' });
	await closeDialog.getByLabel('Close as').selectOption('duplicate');
	await closeDialog.getByLabel('Original bug reference').fill('T-A42');
	await closeDialog.getByRole('button', { name: 'Close item' }).click();
	await expect(closeDialog.getByRole('alert')).toContainText(
		"can't be marked as a duplicate of itself"
	);
	await closeDialog.getByLabel('Original bug reference').fill('T-A45');
	await closeDialog.getByRole('button', { name: 'Close item' }).click();
	await expect(page.getByTestId('duplicate-of')).toContainText('Bug T-A45');

	// Reopen requires note (FIX-9).
	await page.getByRole('button', { name: 'Reopen…' }).click();
	const reopenDialog = page.getByRole('dialog', { name: 'Reopen T-A42' });
	await reopenDialog.getByRole('button', { name: 'Reopen' }).click();
	await expect(reopenDialog.getByRole('alert')).toContainText('Add a note');
	await reopenDialog.getByLabel('Note').fill('Separate root cause from T-A45.');
	await reopenDialog.getByRole('button', { name: 'Reopen' }).click();
	await expect(page.getByTestId('reopen-count')).toContainText('Reopened 2');
});

test('TASK-98.5: keep a fix task recovery under its original bug after navigation', async ({
	page
}) => {
	await open(page, '/work/T-A42');
	await expect(page.getByTestId('bug-fix-section')).toBeVisible();
	await page.evaluate(async () => {
		const path = '/e2e/fakes/modules/workitems.ts';
		const { workItemsApi } = (await import(path)) as typeof import('./fakes/modules/workitems');
		const create = workItemsApi.create;
		const addSteps = workItemsApi.addSteps;
		const ready = Promise.withResolvers<void>();
		const gate = Promise.withResolvers<void>();
		const hold: HeldCapture = { ready: ready.promise, release: gate.resolve, stepWrites: 0 };
		(window as typeof window & { __heldCapture: HeldCapture }).__heldCapture = hold;
		workItemsApi.create = async (...args) => {
			const result = await create(...args);
			ready.resolve();
			await gate.promise;
			return result;
		};
		workItemsApi.addSteps = (...args) => {
			hold.stepWrites++;
			return addSteps(...args);
		};
	});
	const fix = page.getByRole('button', { name: 'Create fix task', exact: true });
	await fix.click();
	const capture = page.getByRole('dialog', { name: /Create fix task/ });
	await capture.getByLabel('Title').fill('Fix the checkout layout');
	await expect(capture.getByTestId('derived-accountable-team')).toBeVisible();
	await capture.getByLabel('Acceptance criteria (optional)').fill('Check the 320px layout');
	await capture.getByRole('button', { name: 'Create task' }).press('Enter');
	await page.evaluate(
		() => (window as typeof window & { __heldCapture: HeldCapture }).__heldCapture.ready
	);

	async function navigate(path: string) {
		await page.evaluate(async (href) => {
			const path = '/e2e/fakes/modules/workitems.ts';
			const { gotoWorkTestRoute } = (await import(
				path
			)) as typeof import('./fakes/modules/workitems');
			await gotoWorkTestRoute(href);
		}, path);
	}

	await navigate('/home');
	await expect(page.getByRole('main', { name: 'Home' })).toBeVisible();
	await page.evaluate(() =>
		(window as typeof window & { __heldCapture: HeldCapture }).__heldCapture.release()
	);
	await navigate('/work');
	await page.getByRole('button', { name: 'New task' }).click();
	const queue = page.getByRole('dialog', { name: /New task/ });
	await expect(queue.getByLabel('Title')).toHaveValue('');
	await queue.getByRole('button', { name: 'Cancel' }).click();

	await navigate('/work/T-A45');
	await fix.click();
	await expect(capture.getByLabel('Title')).toHaveValue('');
	await capture.getByRole('button', { name: 'Cancel' }).click();
	await navigate('/work/T-A42');
	await expect(page).toHaveURL(/\/work\/T-A42$/);
	await fix.click();
	const recovery = page.getByRole('dialog', { name: 'Checklist for T-A60' });
	await expect(recovery.getByRole('textbox', { name: 'Unsaved checklist steps' })).toHaveValue(
		'Check the 320px layout'
	);
	await expect(recovery.getByRole('link', { name: 'Open T-A60' })).toHaveAttribute(
		'href',
		'/work/T-A60'
	);
	expect(
		await page.evaluate(
			() => (window as typeof window & { __heldCapture: HeldCapture }).__heldCapture.stepWrites
		)
	).toBe(0);
});

test('REQUEST page (/work/T-A43 and /work/T-A49): editable Approve and create preview, scoper refusal, Decline/Merge', async ({
	page
}) => {
	// T-A49 was scoped by Alex Kim (viewer) -> Approve disabled with reason (RQS-12).
	await open(page, '/work/T-A49');
	await expect(page.getByRole('button', { name: 'Approve and create…' })).toBeDisabled();
	await expect(page.getByTestId('approve-disabled-reason')).toContainText(
		'The scoper cannot approve their own scoping outcome.'
	);

	// T-A43 was scoped by Juno -> editable Approve and create creates tasks linked to T-A43 (RQS-9).
	await visit(page, '/work/T-A43');
	await expect(page.getByTestId('request-outcome-section')).toContainText('F-11');
	await page.getByRole('button', { name: 'Approve and create…' }).click();
	const approveDialog = page.getByRole('dialog', { name: 'Approve and create from T-A43' });
	const draftInputs = approveDialog.getByTestId('approve-draft-list').locator('input');
	await expect(draftInputs).toHaveCount(2);
	await draftInputs.first().fill('Build adjacent table availability query (v1)');
	await approveDialog.getByRole('button', { name: 'Remove' }).last().click();
	await expect(draftInputs).toHaveCount(1);
	await approveDialog.getByRole('button', { name: 'Approve and create (1)' }).click();
	await expect(page.getByTestId('created-tasks')).toContainText(
		'Build adjacent table availability query (v1)'
	);
});

test('CAPTURE & CMD+K ACTIONS: Actions in Cmd+K open real flows, Report bug validation, similar bugs & discard', async ({
	page
}) => {
	await open(page, '/work');
	await page.keyboard.press('ControlOrMeta+k');
	const cmdk = page.getByRole('dialog', { name: 'Command palette' });
	await expect(cmdk).toBeVisible();
	for (const label of ['New task', 'New project', 'Hire an agent', 'New message', 'Add a person']) {
		await expect(cmdk.getByRole('option', { name: new RegExp(`^${label}\\b`) })).toBeVisible();
	}

	// Open New task from Cmd+K Actions, switch to Bug, verify disabled reason & similar bug match (BUG-2/3/4/9).
	await cmdk.getByRole('option', { name: /^New task\b/ }).click();
	const newDialog = page.getByRole('dialog', { name: /New task/ });
	await newDialog.getByText('Bug', { exact: true }).click();
	const bugDialog = page.getByRole('dialog', { name: /Report a bug/ });
	await expect(bugDialog.getByTestId('bug-submit-reason')).toContainText(
		'Fill in Title and What happened'
	);
	await expect(bugDialog.getByRole('button', { name: 'Report bug' })).toBeDisabled();

	await bugDialog.getByLabel('Title').fill('Pay button clips on phone');
	await expect(bugDialog.getByTestId('similar-items')).toContainText('T-A42');

	// Closing dirty bug dialog asks "Discard this bug report?" (BUG-9).
	await bugDialog.getByRole('button', { name: 'Cancel' }).click();
	await expect(page.getByRole('dialog', { name: 'Discard this bug report?' })).toBeVisible();
	await page.getByRole('button', { name: 'Discard', exact: true }).click();

	// Create a new projectless task from Work header.
	await page.getByRole('button', { name: 'New task' }).click();
	const taskDialog = page.getByRole('dialog', { name: /New task/ });
	await taskDialog.getByLabel('Title').fill('Audit backup retention');
	await taskDialog.getByLabel('Accountable team').selectOption('platform');
	await taskDialog.getByRole('button', { name: 'Create task' }).click();
	await expect(taskDialog).toBeHidden();
	await expect(page.getByText(/Task T-A\d+ saved\./)).toBeVisible();
});

test('BUDGETS: set budget, reached actions (Allow 20% once, agent-PM restriction, stop_pending, extended, viewer scope, unknown outcome)', async ({
	page
}) => {
	// Set budget on T-A44 (no budget yet) with exact micro-USD conversion.
	await open(page, '/work/T-A44');
	await page.getByRole('button', { name: 'Set budget…' }).click();
	const setDialog = page.getByRole('dialog', { name: 'Set budget · T-A44' });
	await setDialog.getByLabel('Limit (USD)').fill('12.50');
	await setDialog.getByRole('button', { name: 'Set budget' }).click();
	await expect(page.getByTestId('task-budget')).toContainText('Budget $12.50');

	// Reached budget on T-A31: Allow 20% more once extends $10 -> $12 and clears hold (BUD-3).
	await visit(page, '/work/T-A31');
	await expect(page.getByTestId('budget-hold-label')).toHaveText('Paused · Budget reached');
	await page.getByRole('button', { name: 'Allow 20% more once' }).click();
	await expect(page.getByTestId('task-budget')).toContainText('Budget $12');
	await expect(page.getByTestId('budget-reached-box')).toHaveCount(0);

	// Stop pending state and already-extended state.
	await visit(page, '/work/T-A31?mock=budget-stop-pending,budget-extended');
	await expect(page.getByTestId('budget-hold-label')).toHaveText('Stopping · Budget reached');
	await expect(page.getByTestId('budget-already-extended')).toHaveText(
		'This budget already used its one 20% extension.'
	);
	await expect(page.getByRole('button', { name: 'Allow 20% more once' })).toHaveCount(0);

	// Agent PM sees person-only message and keeps Stop (BUD-2).
	await visit(page, '/work/T-A31?mock=agent-pm');
	await expect(page.getByTestId('budget-person-only')).toHaveText(
		'Only a person can raise, clear or extend a budget.'
	);
	await expect(page.getByRole('button', { name: 'Raise budget…' })).toHaveCount(0);
	await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible();

	// Viewer sees budget state chip only with ZERO amounts (costs §1 "Who sees amounts").
	await visit(page, '/work/T-A31?mock=viewer');
	await expect(page.getByTestId('cost-state-only')).toBeVisible();
	await expect(page.getByTestId('cost-time-block')).not.toContainText('$');

	// Unknown save outcome -> "Save not confirmed", Discard attempt unblocks reopening, and Check status resolves (BUD-2).
	await visit(page, '/work/T-A40?mock=budget-unknown');
	await page.getByRole('button', { name: 'Change budget…' }).click();
	const changeDialog = page.getByRole('dialog', { name: 'Change budget · T-A40' });
	await changeDialog.getByLabel('Limit (USD)').fill('15');
	await changeDialog.getByRole('button', { name: 'Save budget' }).click();
	await expect(changeDialog.getByTestId('budget-form-error')).toContainText('Save not confirmed');
	await expect(changeDialog.getByRole('button', { name: 'Discard attempt' })).toBeVisible();
	await changeDialog.getByRole('button', { name: 'Check status' }).click();
	await expect(changeDialog).toBeHidden();

	// Stale copy keeps budget hold notice visible while hiding write actions.
	await visit(page, '/work/T-A31?mock=stale');
	await expect(page.getByTestId('budget-hold-label')).toHaveText('Paused · Budget reached');
	await expect(page.getByTestId('budget-actions-stale')).toBeVisible();
	await expect(page.getByRole('button', { name: 'Raise budget…' })).toHaveCount(0);
});

test('STATES & LAYOUT: unsupported (no Retry), error, empty, stale, not found, and 320 px / 200% text', async ({
	page
}) => {
	// Unsupported queue -> explicit "Not available in this version" with NO Retry button and NO header create buttons.
	await open(page, '/work?mock=unsupported');
	await expect(page.getByTestId('resource-unsupported')).toContainText(
		'Not available in this version'
	);
	await expect(page.getByRole('button', { name: 'Retry' })).toHaveCount(0);
	await expect(page.getByRole('button', { name: 'New task' })).toHaveCount(0);

	// Show: Mine with no employee record shows banner and matches zero org items (WORK-2).
	await visit(page, '/work?view=mine&mock=no-employee');
	await expect(page.getByTestId('no-employee-note')).toBeVisible();
	await expect(page.getByTestId('work-card')).toHaveCount(0);
	await expect(page.getByTestId('work-row')).toHaveCount(0);
	// Choosing All clears no-employee-note once widened past Mine scope.
	await selectSavedFilter(page, 'all');
	await expect(page.getByTestId('no-employee-note')).toHaveCount(0);

	// Unsupported private notes & unsupported cost block on /work/T-A40 -> no Retry button.
	await visit(page, '/work/T-A40?mock=notes-unsupported,cost-unsupported');
	await expect(page.getByTestId('cost-unsupported')).toContainText('Not available in this version');
	await expect(
		page.getByTestId('cost-time-block').getByRole('button', { name: /Retry|Try again/ })
	).toHaveCount(0);
	await page.getByRole('tab', { name: 'Private notes' }).click();
	await expect(page.getByTestId('private-notes-unsupported')).toContainText(
		'Not available in this version'
	);

	// Empty queue shows "Nothing needs you in Work" in Needs me.
	await visit(page, '/work?mock=empty');
	await expect(page.getByRole('heading', { name: 'No work yet' })).toBeVisible();

	// Error with Retry.
	await visit(page, '/work?mock=fails');
	await expect(page.getByRole('alert')).toContainText("Couldn't load work");
	await expect(page.getByRole('button', { name: 'Retry' })).toBeVisible();

	// Stale copy banner.
	await visit(page, '/work?mock=stale');
	await expect(page.getByTestId('stale-banner')).toContainText('read-only');

	// Not found page.
	await visit(page, '/work/T-Z999');
	await expect(page).toHaveTitle('Task not found · Work · Agentic Org');
	await expect(page.getByRole('heading', { name: 'Task not found' })).toBeVisible();

	// 320 px with 200% text -> zero horizontal overflow on /work and /work/T-A40.
	await page.setViewportSize({ width: 320, height: 800 });
	await visit(page, '/work');
	await page.addStyleTag({ content: 'html { font-size: 200%; }' });
	await expect(page.getByTestId('needs-me-list')).toBeVisible();
	await noSidewaysScroll(page);

	await visit(page, '/work/T-A40');
	await page.addStyleTag({ content: 'html { font-size: 200%; }' });
	await expect(page.getByTestId('work-detail-header')).toBeVisible();
	await noSidewaysScroll(page);
});

test('PRIVATE NOTES (TASK-67 / ADR-0031): per-agent grouped pane, visibility copy, read-only agent notes, own CRUD + conflict, stale/viewer/no-employee, 320px/200% zoom', async ({
	page
}) => {
	await open(page, '/work/T-A40');

	// Keyboard arrow-key navigation switches from Shared discussion tab to Private notes tab.
	const sharedTab = page.getByRole('tab', { name: /^Shared discussion/ });
	const privateTab = page.getByRole('tab', { name: 'Private notes' });
	await sharedTab.focus();
	await page.keyboard.press('ArrowRight');
	await expect(privateTab).toBeFocused();
	await expect(privateTab).toHaveAttribute('aria-selected', 'true');

	const pane = page.getByTestId('private-notes-pane');
	await expect(pane).toBeVisible();

	// Plain-language visibility notice and zero internal jargon.
	await expect(pane.getByTestId('private-notes-audience')).toContainText(
		'Visible to people and the author; hidden from other agents'
	);
	const paneText = (await pane.textContent()) ?? '';
	expect(paneText).not.toMatch(/ADR-0031|org-store|PN-0|task-notes\.db/i);

	// Grouped by author: signed-in person (Alex Kim) first, then agents (Sam Okafor, Noor Haddad), then Avery Stone.
	const groups = pane.getByTestId('private-note-author-group');
	await expect(groups).toHaveCount(4);
	await expect(groups.nth(0)).toHaveAttribute('data-author-id', 'you');
	await expect(groups.nth(1)).toHaveAttribute('data-author-id', 'sam');
	await expect(groups.nth(2)).toHaveAttribute('data-author-id', 'noor');
	await expect(groups.nth(3)).toHaveAttribute('data-author-id', 'avery');

	// Agent groups display Agent badge, Read-only badge, edited indicator, and ZERO write controls.
	const samGroup = pane.locator('[data-testid=private-note-author-group][data-author-id=sam]');
	await expect(samGroup.getByTestId('private-note-author-kind')).toHaveText('Agent');
	await expect(samGroup.getByTestId('private-note-readonly-badge')).toContainText('Read-only');
	await expect(samGroup.getByTestId('private-note')).toHaveCount(2);
	await expect(samGroup.getByTestId('private-note-edited')).toContainText('Edited');
	await expect(samGroup.getByRole('button', { name: /^Edit$/ })).toHaveCount(0);
	await expect(samGroup.getByRole('button', { name: /^Delete$/ })).toHaveCount(0);
	await expect(samGroup.getByRole('button', { name: /Publish/ })).toHaveCount(0);

	const noorGroup = pane.locator('[data-testid=private-note-author-group][data-author-id=noor]');
	await expect(noorGroup.getByTestId('private-note-author-kind')).toHaveText('Agent');
	await expect(noorGroup.getByRole('button', { name: /^Edit$/ })).toHaveCount(0);
	await expect(noorGroup.getByRole('button', { name: /^Delete$/ })).toHaveCount(0);
	await expect(noorGroup.getByRole('button', { name: /Publish/ })).toHaveCount(0);

	// Other person's group (Avery Stone) is also strictly read-only.
	const averyGroup = pane.locator('[data-testid=private-note-author-group][data-author-id=avery]');
	await expect(averyGroup.getByTestId('private-note-author-kind')).toHaveText('Person');
	await expect(averyGroup.getByRole('button', { name: /^Edit$/ })).toHaveCount(0);
	await expect(averyGroup.getByRole('button', { name: /^Delete$/ })).toHaveCount(0);
	await expect(averyGroup.getByRole('button', { name: /Publish/ })).toHaveCount(0);

	// Author filter pills isolate one agent's private notes cleanly, then restore All authors.
	const filterBar = pane.getByTestId('private-notes-author-filter');
	await filterBar.locator('[data-author-filter=sam]').click();
	await expect(groups).toHaveCount(1);
	await expect(groups.first()).toHaveAttribute('data-author-id', 'sam');
	await filterBar.getByRole('button', { name: /All authors/ }).click();
	await expect(groups).toHaveCount(4);

	// Author group collapse & expand disclosure works accessibly (with distinct author-qualified name).
	const samToggle = samGroup.getByRole('button', { name: /Sam Okafor: 2 notes/ });
	await expect(samToggle).toHaveAttribute('aria-expanded', 'true');
	await samToggle.click();
	await expect(samToggle).toHaveAttribute('aria-expanded', 'false');
	await expect(samGroup.getByTestId('private-note')).toHaveCount(0);
	await samToggle.click();
	await expect(samToggle).toHaveAttribute('aria-expanded', 'true');
	await expect(samGroup.getByTestId('private-note')).toHaveCount(2);

	// Human creates, edits, and deletes their own private note.
	await pane.getByLabel(/Add a private note/).fill('Initial private check');
	await pane.getByRole('button', { name: 'Save private note' }).click();
	const createdNote = pane.getByTestId('private-note').filter({ hasText: 'Initial private check' });
	await expect(createdNote).toBeVisible();
	const createdNoteId = await createdNote.getAttribute('data-note-id');
	expect(createdNoteId).toBeTruthy();
	const createdNoteItem = pane.locator(`[data-note-id="${createdNoteId}"]`);

	await createdNoteItem.getByRole('button', { name: 'Edit' }).click();
	await createdNoteItem.getByLabel('Edit private note').fill('Updated private check after review');
	await createdNoteItem.getByRole('button', { name: 'Save note' }).click();
	await expect(createdNoteItem).toContainText('Updated private check after review');
	await expect(createdNoteItem.getByTestId('private-note-edited')).toContainText('Edited');

	await createdNoteItem.getByRole('button', { name: 'Delete' }).click();
	const deleteDialog = page.getByRole('dialog', { name: 'Delete this private note?' });
	await expect(deleteDialog).toBeVisible();
	await deleteDialog.getByRole('button', { name: 'Delete note' }).click();
	await expect(createdNoteItem).toHaveCount(0);

	// Regression: deleting the last note under an active author filter resets filter to All authors
	// so adding a new note for that author later stays on All authors instead of snapping back.
	await filterBar.locator('[data-author-filter=you]').click();
	await expect(groups).toHaveCount(1);
	await expect(groups.first()).toHaveAttribute('data-author-id', 'you');
	const seedOwnNote = pane.locator('[data-note-id="pn-40-1"]');
	await seedOwnNote.getByRole('button', { name: 'Delete' }).click();
	await expect(deleteDialog).toBeVisible();
	await deleteDialog.getByRole('button', { name: 'Delete note' }).click();
	await expect(groups).toHaveCount(3);
	await expect(filterBar.getByRole('button', { name: /All authors/ })).toHaveAttribute(
		'aria-pressed',
		'true'
	);
	await pane.getByLabel(/Add a private note/).fill('Fresh note after filter reset');
	await pane.getByRole('button', { name: 'Save private note' }).click();
	await expect(groups).toHaveCount(4);
	await expect(filterBar.getByRole('button', { name: /All authors/ })).toHaveAttribute(
		'aria-pressed',
		'true'
	);

	// Revision conflict recovery on edit preserves draft text and retries cleanly after reload.
	await visit(page, '/work/T-A40?mock=notes-conflict');
	await page.getByRole('tab', { name: 'Private notes' }).click();
	const mySeedNote = page.locator('[data-note-id="pn-40-1"]');
	await mySeedNote.getByRole('button', { name: 'Edit' }).click();
	await mySeedNote
		.getByLabel('Edit private note')
		.fill('Double-check Stripe webhook retries + idempotency');
	await mySeedNote.getByRole('button', { name: 'Save note' }).click();
	await expect(mySeedNote.getByRole('alert')).toContainText('changed in another session');
	await mySeedNote.getByRole('button', { name: 'Reload latest revision' }).click();
	await expect(mySeedNote.getByRole('alert')).toHaveCount(0);
	await expect(mySeedNote.getByLabel('Edit private note')).toHaveValue(
		'Double-check Stripe webhook retries + idempotency'
	);
	await mySeedNote.getByRole('button', { name: 'Save note' }).click();
	await expect(mySeedNote).toContainText('Double-check Stripe webhook retries + idempotency');

	// Stale read-only mode hides composer and all edit/delete/publish buttons while keeping notes readable.
	await visit(page, '/work/T-A40?mock=stale');
	await page.getByRole('tab', { name: 'Private notes' }).click();
	await expect(page.getByTestId('private-notes-stale-note')).toBeVisible();
	await expect(page.getByTestId('private-note-composer')).toHaveCount(0);
	await expect(
		page.getByTestId('private-notes-pane').getByRole('button', { name: /^Edit$/ })
	).toHaveCount(0);
	await expect(
		page.getByTestId('private-notes-pane').getByRole('button', { name: /^Delete$/ })
	).toHaveCount(0);
	await expect(
		page.getByTestId('private-notes-pane').getByRole('button', { name: /Publish/ })
	).toHaveCount(0);

	// Viewer-only role & no-employee account hide composer and all write buttons while keeping notes readable.
	for (const mode of ['viewer', 'no-employee']) {
		await visit(page, `/work/T-A40?mock=${mode}`);
		await page.getByRole('tab', { name: 'Private notes' }).click();
		await expect(page.getByTestId('private-notes-readonly-reason')).toBeVisible();
		await expect(page.getByTestId('private-note-composer')).toHaveCount(0);
		await expect(
			page.getByTestId('private-notes-pane').getByRole('button', { name: /^Edit$/ })
		).toHaveCount(0);
		await expect(
			page.getByTestId('private-notes-pane').getByRole('button', { name: /^Delete$/ })
		).toHaveCount(0);
		await expect(
			page.getByTestId('private-notes-pane').getByRole('button', { name: /Publish/ })
		).toHaveCount(0);
	}

	// Unsupported (no Retry button) and Error (with Retry button) resource states.
	await visit(page, '/work/T-A40?mock=notes-unsupported');
	await page.getByRole('tab', { name: 'Private notes' }).click();
	await expect(page.getByTestId('private-notes-unsupported')).toContainText(
		'Not available in this version'
	);
	await expect(
		page.getByTestId('private-notes-pane').getByRole('button', { name: /Retry/ })
	).toHaveCount(0);

	await visit(page, '/work/T-A40?mock=notes-fails');
	await page.getByRole('tab', { name: 'Private notes' }).click();
	await expect(page.getByTestId('private-notes-error')).toBeVisible();
	await expect(
		page.getByTestId('private-notes-pane').getByRole('button', { name: 'Retry' })
	).toBeVisible();

	// 320 px narrow viewport with 200% text scale while Private notes pane is open -> zero horizontal overflow.
	await page.setViewportSize({ width: 320, height: 800 });
	await visit(page, '/work/T-A40');
	await page.addStyleTag({ content: 'html { font-size: 200%; }' });
	await page.getByRole('tab', { name: 'Private notes' }).click();
	await expect(page.getByTestId('private-notes-list')).toBeVisible();
	await noSidewaysScroll(page);
	await shot(page, 'work-private-notes-320-200pct');
});

test('WORK-board Wave 4A regressions: older-Done search keeps Done lane + live announce, clamped title opens tooltip on focus', async ({
	page
}) => {
	await open(page);
	await page
		.getByRole('tablist', { name: 'Work', exact: true })
		.getByRole('tab', { name: /^Tasks/ })
		.click();
	await selectSavedFilter(page, 'all');
	await expect(page.getByTestId('work-board')).toBeVisible();

	// Searching an older (>7d) Done task keeps Done lane + Done history popover visible (never 0 lanes).
	const searchInput = page.getByRole('searchbox', { name: /Search/i }).first();
	await searchInput.fill('T-A29');
	const toggleDone = page.getByTestId('toggle-all-done');
	await expect(toggleDone).toBeVisible();
	await expect(page.getByTestId('board-search-live')).toContainText('1 lane');

	// Switching Done history to All done reveals T-A29 and keeps search live announcements working.
	await toggleDone.click();
	await page.getByRole('menuitem', { name: 'All done' }).click();
	await expect(page.locator('[data-testid=work-card][data-ref=T-A29]')).toBeVisible();
	await expect(page.getByTestId('board-search-live')).toContainText(
		'1 matching items across 1 lane'
	);

	// Unclamped card title does not open a tooltip on keyboard focus; clamped title opens tooltip on focus and closes on Escape.
	await searchInput.fill('');
	const firstTitle = page.locator('.work-bcard a.bcard-title').first();
	await expect(firstTitle).toBeVisible();
	await firstTitle.focus();
	await expect(page.getByRole('tooltip')).toHaveCount(0);
	await firstTitle.blur();

	await firstTitle.evaluate((el) => {
		el.style.maxHeight = '10px';
	});
	await firstTitle.focus();
	await expect(page.getByRole('tooltip')).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(page.getByRole('tooltip')).toBeHidden();
});

for (const mode of ['create', 'add to existing', 'shared comment'] as const) {
	test(`TASK-98.5: recover ${mode} after an exact replay loses one staged attachment`, async ({
		page
	}) => {
		const isDiscussion = mode === 'shared comment';
		await open(page, `/work${isDiscussion ? '/T-A40' : ''}?mock=attachment-replay-missing`);
		if (mode === 'create') {
			await page.getByRole('button', { name: 'New task' }).click();
		} else if (mode === 'add to existing') {
			await page.keyboard.press('ControlOrMeta+k');
			await page.getByRole('option', { name: /^New task\b/ }).click();
			await page
				.getByRole('dialog', { name: /New task/ })
				.getByText('Bug', { exact: true })
				.click();
		}
		const editor = isDiscussion
			? page.getByTestId('discussion-section')
			: page.getByRole('dialog', { name: mode === 'create' ? /New task/ : /Report a bug/ });
		const draft = editor.getByLabel(isDiscussion ? 'Add a shared comment' : 'Title');
		const text = mode === 'add to existing' ? 'Pay button clips on phone' : 'Keep this Work draft';
		await draft.fill(text);
		if (mode === 'create') await editor.getByLabel('Accountable team').selectOption('platform');

		await editor.getByLabel('Attach files').setInputFiles([
			{ name: 'unavailable.txt', mimeType: 'text/plain', buffer: Buffer.from('replace me') },
			{ name: 'retained.txt', mimeType: 'text/plain', buffer: Buffer.from('keep me') }
		]);
		const unavailable = editor
			.getByTestId('staged-attachment')
			.filter({ hasText: 'unavailable.txt' });
		const retained = editor.getByTestId('staged-attachment').filter({ hasText: 'retained.txt' });
		await expect(unavailable).toHaveAttribute('data-status', 'ready');
		await expect(retained).toHaveAttribute('data-status', 'ready');

		const submit =
			mode === 'add to existing'
				? editor
						.getByTestId('similar-items')
						.getByRole('listitem')
						.filter({ hasText: 'T-A42' })
						.getByRole('button', { name: 'This is the same bug' })
				: editor.getByRole('button', {
						name: isDiscussion ? 'Post shared comment' : 'Create task',
						exact: true
					});
		const retry = editor.getByRole('button', {
			name: isDiscussion ? 'Retry comment' : 'Retry save'
		});
		await submit.click();
		await expect(draft).toBeDisabled();
		await retry.click();
		await expect(editor.getByRole('alert')).toContainText('Not found.');
		await expect(draft).toBeDisabled();
		await retry.click();
		await expect(editor.getByRole('alert')).toContainText(
			'Retry or remove the unavailable attachment'
		);
		await expect(draft).toBeEnabled();
		await expect(draft).toHaveValue(text);
		await expect(unavailable).toHaveAttribute('data-status', 'error');
		await expect(retained).toHaveAttribute('data-status', 'ready');
		await expect(submit).toBeDisabled();

		await editor.getByRole('button', { name: 'Retry unavailable.txt' }).click();
		await expect(unavailable).toHaveAttribute('data-status', 'ready');
		await submit.click();
		if (mode === 'create') {
			await expect(editor).toBeHidden();
			await expect(page.getByText('Task T-A60 saved.', { exact: true })).toBeVisible();
		} else {
			const comments = page.getByTestId('shared-comments');
			await expect(comments.getByText(text, { exact: true })).toHaveCount(1);
			await expect(comments.getByText('unavailable.txt', { exact: true })).toHaveCount(1);
			await expect(comments.getByText('retained.txt', { exact: true })).toHaveCount(1);
		}
	});
}

test('TASK-98.5: recover a refused comment after the Work detail remounts during replay', async ({
	page
}) => {
	await open(page, '/work/T-A40?mock=attachment-replay-remount');
	const discussion = page.getByTestId('discussion-section');
	const input = discussion.getByLabel('Add a shared comment');
	const text = 'Keep this comment through the detail reload';
	await input.fill(text);
	await discussion.getByLabel('Attach files').setInputFiles([
		{ name: 'expired.txt', mimeType: 'text/plain', buffer: Buffer.from('upload again') },
		{ name: 'kept.txt', mimeType: 'text/plain', buffer: Buffer.from('keep staged') }
	]);
	const expired = discussion.getByTestId('staged-attachment').filter({ hasText: 'expired.txt' });
	const kept = discussion.getByTestId('staged-attachment').filter({ hasText: 'kept.txt' });
	await expect(expired).toHaveAttribute('data-status', 'ready');
	await expect(kept).toHaveAttribute('data-status', 'ready');

	const post = discussion.getByRole('button', { name: 'Post shared comment', exact: true });
	await post.click();
	await discussion.getByRole('button', { name: 'Retry comment', exact: true }).click();
	await expect(discussion.getByRole('button', { name: 'Posting…' })).toBeDisabled();
	await page.getByRole('textbox', { name: 'Add step', exact: true }).fill('Reload Work details');
	await page.getByRole('button', { name: 'Add step', exact: true }).click();
	await expect(page.getByRole('heading', { name: "Couldn't load this work item" })).toBeVisible();
	await expect(discussion).toHaveCount(0);

	await page.getByRole('button', { name: 'Retry', exact: true }).click();
	await expect(discussion.getByRole('button', { name: 'Posting…' })).toBeDisabled();
	await expect(input).toHaveValue(text);
	await page.getByRole('textbox', { name: 'Add step', exact: true }).fill('Let the replay settle');
	await page.getByRole('button', { name: 'Add step', exact: true }).click();
	await expect(input).toBeEnabled();
	await expect(input).toHaveValue(text);
	await expect(discussion.getByRole('alert')).toContainText(
		'Retry or remove the unavailable attachment'
	);
	await expect(expired).toHaveAttribute('data-status', 'error');
	await expect(kept).toHaveAttribute('data-status', 'ready');
	await expect(post).toBeDisabled();

	await discussion.getByRole('button', { name: 'Retry expired.txt' }).click();
	await expect(expired).toHaveAttribute('data-status', 'ready');
	await post.click();
	const comments = discussion.getByTestId('shared-comments');
	await expect(comments.getByText(text, { exact: true })).toHaveCount(1);
	await expect(comments.getByText('expired.txt', { exact: true })).toHaveCount(1);
	await expect(comments.getByText('kept.txt', { exact: true })).toHaveCount(1);
});

test('TASK-371: a blocked agent run links its tool approval to the Inbox item', async ({
	page
}) => {
	const pageErrors: string[] = [];
	page.on('pageerror', (e) => pageErrors.push(e.message));
	const itemId = 'office-hq:tool_approval:kai:ap-1';
	await open(page);
	await page.evaluate(async (id) => {
		const work =
			(await import('/e2e/fakes/modules/workitems.ts')) as typeof import('./fakes/modules/workitems');
		const inbox =
			(await import('/e2e/fakes/modules/inbox.ts')) as typeof import('./fakes/modules/inbox');
		const task = work.workItemsApi.task;
		work.workItemsApi.task = async (orgId, ref) => ({
			...(await task(orgId, ref)),
			run: {
				agent: { id: 'kai', name: 'Kai Lindqvist' },
				state: 'blocked',
				blocker: { kind: 'approval', tool: 'Bash', inboxItemId: id }
			}
		});
		const list = inbox.inboxApi.list;
		inbox.inboxApi.list = async (orgId) => {
			const items = await list(orgId);
			return [{ ...items[0], id, title: 'Kai requests approval to use Bash' }, ...items];
		};
	}, itemId);
	await page.getByRole('link', { name: 'Open T-A44' }).click();
	const run = page.getByTestId('task-run');
	await expect(run).toContainText('Waiting on approval for Bash');
	await run.getByRole('link', { name: 'Review in Inbox' }).click();
	await expect(page).toHaveURL(`/inbox?item=${encodeURIComponent(itemId)}`);
	await expect(page.locator('#triage-detail-heading')).toHaveText(
		'Kai requests approval to use Bash'
	);
	expect(pageErrors).toEqual([]);
});
