import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { enterMockedOrganization } from './mock-organization';
import { visit } from './ready';
import { shot } from './shot';
import { signInAsAdmin } from './web-session';

const org = {
	id: 'org-files',
	name: 'Lumen Labs',
	created_at: '2026-11-18T00:00:00Z',
	recovery: 'acknowledged' as const
};
const base = '/api/v1/organizations/*';
const uploadId = '0193a5c0-0000-7000-8000-000000000090';
const privateId = '0193a5c0-0000-7000-8000-000000000091';
const projectAttachmentId = '0193a5c0-0000-7000-8000-000000000092';
const projectId = '0193a5c0-0000-7000-8000-000000000093';
const savedProjectId = '0193a5c0-0000-7000-8000-000000000094';
const projectUploadId = '0193a5c0-0000-7000-8000-000000000095';
const mime = 'application/vnd.openxmlformats-officedocument.wordprocessingml.document';
const contents = Buffer.from('fixture bytes for the authenticated download');
const thumbnail = Buffer.from(
	'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC',
	'base64'
);
const baseFile = {
	content_sha256: 'd'.repeat(64),
	filename: 'draft.docx',
	artifact_status: 'final',
	mime_type: mime,
	byte_count: contents.length,
	created_at: org.created_at,
	updated_at: org.created_at,
	uploaded_by_employee_id: 'person-1'
};

async function createProject(page: Page) {
	await page.evaluate(async (project_id) => {
		const saved = JSON.parse(localStorage.getItem('agentic-org.mock.connections') ?? '[]');
		const id = saved.at(-1).organization.id as string;
		await (
			window as unknown as { __mockOrgChange: (id: string, command: object) => Promise<unknown> }
		).__mockOrgChange(id, {
			method: 'project.create',
			params: { project_id, general_area_id: 'project-files-area', name: 'Attachments pilot' }
		});
	}, projectId);
}

test(
	'TASK-98.5: upload, retry, edit and download a private file without exposing it in Project Files',
	{ tag: '@webkit' },
	async ({ page, browserName }) => {
		// Playwright's WebKit interception rejects a mocked 304 as a redirect.
		const conditionalStatus = browserName === 'webkit' ? 200 : 304;
		await page.emulateMedia({ reducedMotion: 'reduce' });
		const requests: { method: string; query: URLSearchParams }[] = [];
		const privateRegistrations: Record<string, unknown>[] = [];
		const projectRegistrations: Record<string, unknown>[] = [];
		let uploads = 0;
		let file: Record<string, unknown> | undefined;
		let savedProjectFile: Record<string, unknown> | undefined;
		let nextUploadId = uploadId;
		let edits = 0;
		await page.route(`**${base}/attachments`, async (route) => {
			expect(route.request().headers()['x-attachment-filename']).toBe('draft.docx');
			expect(route.request().headers()['x-org-session-proof']).toBeTruthy();
			uploads++;
			await route.fulfill({
				status: 201,
				json: { result: { ...baseFile, upload_id: nextUploadId } }
			});
		});
		await page.route(`**${base}/attachments/${privateId}`, async (route) => {
			expect(route.request().headers()['x-org-session-proof']).toBeTruthy();
			await route.fulfill({ status: 200, contentType: mime, body: contents });
		});
		let finishDownload!: () => void;
		const thumbnailResponseReady = new Promise<void>((resolve) => (finishDownload = resolve));
		const etag = '"project-draft-v1"';
		await page.route(`**${base}/attachments/${projectAttachmentId}`, async (route) => {
			const headers = route.request().headers();
			expect(headers['x-org-session-proof']).toBeTruthy();
			if (headers['if-none-match']) {
				expect(headers['if-none-match']).toBe(etag);
				if (conditionalStatus === 304) {
					await route.fulfill({ status: 304, headers: { etag } });
					return;
				}
			}
			await thumbnailResponseReady;
			await route.fulfill({
				status: 200,
				contentType: 'image/png',
				body: thumbnail,
				headers: { etag }
			});
		});
		await page.route(`**${base}/files**`, async (route) => {
			const req = route.request();
			const url = new URL(req.url());
			const method = req.method();
			expect(req.headers()['x-org-session-proof']).toBeTruthy();
			requests.push({ method, query: url.searchParams });
			if (method === 'GET') {
				const targetId = url.searchParams.get('target_id');
				const projectFile = {
					...baseFile,
					id: projectAttachmentId,
					filename: 'project-draft.png',
					mime_type: 'image/png',
					byte_count: thumbnail.length,
					width: 1,
					height: 1,
					title: 'Project draft',
					scope: 'shared',
					target_kind: 'project',
					target_id: targetId
				};
				await route.fulfill({
					json: {
						result: {
							attachments: targetId
								? [projectFile, file, savedProjectFile].filter(Boolean)
								: file
									? [file]
									: []
						}
					}
				});
				return;
			}
			const body = req.postDataJSON();
			if (method === 'POST' && body.target_kind === 'project') {
				expect(body).toMatchObject({
					upload_id: projectUploadId,
					target_id: projectId,
					title: 'Project handover'
				});
				projectRegistrations.push(body);
				if (projectRegistrations.length === 1) {
					savedProjectFile = {
						...baseFile,
						id: savedProjectId,
						title: body.title,
						description: body.description,
						artifact_status: body.artifact_status,
						scope: 'shared',
						target_kind: 'project',
						target_id: projectId
					};
					await route.fulfill({
						status: 503,
						json: { error: { code: 'unavailable', message: 'Project save reply was lost.' } }
					});
					return;
				}
				expect(body).toEqual(projectRegistrations[0]);
				await route.fulfill({ status: 201, json: { result: { attachment: savedProjectFile } } });
				return;
			}
			if (method === 'POST') {
				expect(body).toMatchObject({
					upload_id: uploadId,
					target_kind: 'user_private',
					title: 'Private draft'
				});
				expect(body).not.toHaveProperty('target_id');
				privateRegistrations.push(body);
				if (privateRegistrations.length === 1) {
					file = {
						...baseFile,
						id: privateId,
						scope: 'user_private',
						target_kind: 'user_private',
						title: body.title,
						description: body.description,
						artifact_status: body.artifact_status
					};
					await route.fulfill({
						status: 503,
						json: { error: { code: 'unavailable', message: 'Private save reply was lost.' } }
					});
					return;
				}
				expect(body).toEqual(privateRegistrations[0]);
			} else {
				expect(method).toBe('PATCH');
				expect(url.pathname.endsWith(privateId)).toBe(true);
				expect(body.artifact_status).toBe(++edits === 1 ? 'review' : 'draft');
				expect(body).not.toHaveProperty('title');
				expect(body).not.toHaveProperty('description');
				if (edits === 2) {
					// The first save landed, then another tab changed the same field.
					file = { ...file, artifact_status: 'archived' };
					await route.fulfill({
						status: 503,
						json: { error: { code: 'unavailable', message: 'Connection lost.' } }
					});
					return;
				}
				file = { ...file, artifact_status: body.artifact_status };
			}
			await route.fulfill({
				status: method === 'POST' ? 201 : 200,
				json: { result: { attachment: file } }
			});
		});

		await signInAsAdmin(page, [org]);
		await enterMockedOrganization(page, org.name);
		await visit(page, '/files');
		await expect(page.getByRole('heading', { name: 'My Private Files' })).toBeVisible();
		await expect(page.getByText('No files here yet')).toBeVisible();
		await page
			.locator('input[type=file]')
			.setInputFiles({ name: 'draft.docx', mimeType: mime, buffer: contents });
		await expect(page.getByTestId('staged-attachment')).toHaveAttribute('data-status', 'ready');
		await page.getByLabel('Title (optional)').fill('Private draft');
		await page.getByLabel('Description', { exact: true }).fill(' Draft notes\nSecond line\n');
		await page.getByRole('button', { name: 'Save file', exact: true }).click();
		await expect(
			page.getByRole('alert').filter({ hasText: 'Private save reply was lost.' })
		).toBeVisible();
		await expect(page.getByRole('heading', { name: 'Private draft' })).toHaveCount(0);
		await expect(page.getByLabel('Title (optional)')).toBeDisabled();
		await expect(page.getByLabel('Description', { exact: true })).toBeDisabled();
		await expect(page.getByLabel('Status', { exact: true })).toBeDisabled();
		await expect(page.getByRole('button', { name: 'Choose file' })).toBeDisabled();
		await expect(page.getByRole('button', { name: 'Remove draft.docx' })).toBeDisabled();
		await page.getByRole('button', { name: 'Retry original save', exact: true }).click();
		await expect(page.getByRole('heading', { name: 'Private draft' })).toBeVisible();
		await expect(
			page.getByRole('status').filter({ hasText: 'Saved Private draft.' })
		).toBeVisible();
		expect(privateRegistrations).toHaveLength(2);
		expect(uploads).toBe(1);

		await page.getByRole('button', { name: 'Edit details for Private draft', exact: true }).click();
		await expect(page.getByLabel('Title', { exact: true })).toBeFocused();
		await expect(page.getByLabel('Description', { exact: true })).toHaveValue(
			' Draft notes\nSecond line\n'
		);
		file = { ...file, title: 'Private review' };
		const privateStatus = page.getByLabel('Status', { exact: true });
		await expect(privateStatus).toHaveCSS('appearance', 'none');
		await privateStatus.selectOption('review');
		await page.getByRole('button', { name: 'Save changes', exact: true }).click();
		await expect(page.getByRole('heading', { name: 'Private review' })).toBeVisible();
		const editPrivate = page.getByRole('button', {
			name: 'Edit details for Private review',
			exact: true
		});
		await editPrivate.click();
		await page.getByLabel('Status', { exact: true }).selectOption('draft');
		await page.getByRole('button', { name: 'Save changes', exact: true }).click();
		await expect(
			page.getByRole('alert').filter({ hasText: 'Save could not be confirmed.' })
		).toBeVisible();
		await expect(page.getByRole('button', { name: 'Save changes', exact: true })).toHaveCount(0);
		await expect(editPrivate).toBeFocused();
		await editPrivate.click();
		await expect(page.getByLabel('Status', { exact: true })).toHaveValue('archived');
		await page.getByRole('button', { name: 'Cancel', exact: true }).click();

		const download = page.waitForEvent('download');
		await page.getByTestId('download-attachment').click();
		expect((await download).suggestedFilename()).toBe('draft.docx');
		await shot(page, 'my-private-files');
		const scan = await new AxeBuilder({ page })
			.include('[data-testid="files-workspace"]')
			.withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
			.analyze();
		expect(scan.violations).toEqual([]);

		await createProject(page);
		await visit(page, `/projects/${projectId}`);
		await page.getByRole('link', { name: 'Files', exact: true }).click();
		await expect(page.getByRole('heading', { name: 'Project Files', exact: true })).toBeVisible();
		await expect(page.getByRole('heading', { name: 'Project draft' })).toBeVisible();
		const image = page.getByTestId('attachment-image');
		await image.scrollIntoViewIfNeeded();
		await expect(image).toHaveAttribute('data-status', 'loading');
		const loading = await image.boundingBox();
		finishDownload();
		await expect(image).toHaveAttribute('data-status', 'ready');
		expect((await image.boundingBox())?.height).toBe(loading?.height);
		const conditional = page.waitForResponse(
			(response) =>
				response.url().endsWith(`/attachments/${projectAttachmentId}`) &&
				response.status() === conditionalStatus &&
				response.request().headers()['if-none-match'] === etag
		);
		const preview = page.getByRole('button', { name: 'View Project draft' });
		await preview.click();
		await conditional;
		const lightbox = page.getByTestId('image-lightbox');
		await expect(lightbox.getByRole('img', { name: 'Project draft' })).toHaveJSProperty(
			'naturalWidth',
			1
		);
		await page.keyboard.press('Escape');
		await expect(lightbox).toBeHidden();
		await expect(preview).toBeFocused();
		const projectUrl = page.url();
		await preview.click();
		await expect(lightbox).toBeVisible();
		await page.evaluate(() => window.history.back());
		await expect(lightbox).toBeHidden();
		await expect(page).toHaveURL(projectUrl);
		await expect(preview).toBeFocused();
		await preview.click();
		await expect(lightbox.getByRole('img', { name: 'Project draft' })).toHaveJSProperty(
			'naturalWidth',
			1
		);
		await page.route(
			`**/attachments/${projectAttachmentId}`,
			async (route) => {
				expect(route.request().headers()['if-none-match']).toBeUndefined();
				await route.fulfill({
					status: 403,
					json: { error: { code: 'not_authorized', message: 'Image access denied.' } }
				});
			},
			{ times: 1 }
		);
		await lightbox.getByRole('button', { name: /^Download / }).click();
		await expect(lightbox.getByTestId('attachment-image')).toHaveAttribute('data-status', 'error');
		await expect(lightbox.getByRole('img', { name: 'Project draft' })).toHaveCount(0);
		await page.keyboard.press('Escape');
		await expect(lightbox).toBeHidden();
		await expect(page.getByRole('button', { name: 'Retry Project draft' })).toBeFocused();
		await expect(image).toHaveAttribute('data-status', 'error');
		await expect(image.getByRole('img')).toHaveCount(0);
		await expect(page.getByRole('heading', { name: 'Private review' })).toHaveCount(0);
		nextUploadId = projectUploadId;
		await page
			.locator('input[type=file]')
			.setInputFiles({ name: 'draft.docx', mimeType: mime, buffer: contents });
		await expect(page.getByTestId('staged-attachment')).toHaveAttribute('data-status', 'ready');
		await page.getByLabel('Title (optional)').fill('Project handover');
		await page.getByLabel('Description', { exact: true }).fill('Release notes');
		await page.getByLabel('Status', { exact: true }).selectOption('review');
		await page.getByRole('button', { name: 'Save file', exact: true }).click();
		await expect(
			page.getByRole('alert').filter({ hasText: 'Project save reply was lost.' })
		).toBeVisible();
		await expect(page.getByRole('heading', { name: 'Project handover' })).toHaveCount(0);
		await expect(page.getByLabel('Title (optional)')).toBeDisabled();
		await expect(page.getByLabel('Description', { exact: true })).toBeDisabled();
		await expect(page.getByLabel('Status', { exact: true })).toBeDisabled();
		await expect(page.getByRole('button', { name: 'Choose file' })).toBeDisabled();
		await expect(page.getByRole('button', { name: 'Remove draft.docx' })).toBeDisabled();
		await page.getByRole('button', { name: 'Retry original save', exact: true }).click();
		await expect(page.getByRole('heading', { name: 'Project handover' })).toBeVisible();
		expect(projectRegistrations).toHaveLength(2);
		expect(uploads).toBe(2);
		expect(
			requests
				.filter(({ method }) => method === 'GET')
				.some(
					({ query }) =>
						query.get('scope') === 'user_private' &&
						query.get('target_kind') === 'user_private' &&
						!query.has('target_id')
				)
		).toBe(true);
		expect(
			requests
				.filter(({ method }) => method === 'GET')
				.some(
					({ query }) =>
						query.get('scope') === 'shared' &&
						query.get('target_kind') === 'project' &&
						query.get('target_id') === projectId
				)
		).toBe(true);
		await page.locator('html').evaluate((root) => {
			root.dataset.uiTheme = 'cozy';
		});
		await shot(page, 'project-files-cozy');

		// An expired in-memory proof plus missing persisted proof ends the session during download.
		await page.getByRole('button', { name: 'Retry Project draft' }).click();
		await expect(image.getByRole('img', { name: 'Project draft' })).toHaveJSProperty(
			'naturalWidth',
			1
		);
		await preview.click();
		await expect(lightbox.getByRole('img', { name: 'Project draft' })).toBeVisible();
		await page.evaluate(
			async ({ organizationId, attachment }) => {
				const { mountSessionEndPreview } = await import('/e2e/session-browser-harness.ts');
				await mountSessionEndPreview(organizationId, attachment);
			},
			{
				organizationId: org.id,
				attachment: {
					...baseFile,
					id: projectAttachmentId,
					title: 'Project draft',
					filename: 'project-draft.png',
					byte_count: thumbnail.length,
					mime_type: 'image/png',
					artifact_status: 'final' as const
				}
			}
		);
		const retainedPreview = page.getByTestId('session-end-preview').getByTestId('attachment-image');
		await expect(retainedPreview.getByRole('img')).toHaveJSProperty('naturalWidth', 1);
		await page.evaluate(async () => {
			const { createSessionStore } = await import('/src/lib/platform/auth/session-store.ts');
			await createSessionStore(indexedDB).clear();
		});
		await page.route(
			`**/attachments/${projectAttachmentId}`,
			async (route) => {
				expect(route.request().headers()['x-org-session-proof']).toBeTruthy();
				await route.fulfill({
					status: 401,
					json: { error: { code: 'not_authorized', message: 'Session ended.' } }
				});
			},
			{ times: 1 }
		);
		await lightbox.getByRole('button', { name: /^Download / }).click();
		await expect(retainedPreview).toHaveAttribute('data-status', 'error');
		await expect(retainedPreview.getByRole('img')).toHaveCount(0);
	}
);

test('TASK-98.5: definitive file validation lets the same upload be corrected', async ({
	page
}) => {
	const registrations: Record<string, unknown>[] = [];
	let uploads = 0;
	let reads = 0;
	let saved: Record<string, unknown> | undefined;
	await page.route(`**${base}/attachments`, (route) =>
		route
			.fulfill({
				status: 201,
				json: { result: { ...baseFile, upload_id: uploadId } }
			})
			.then(() => {
				uploads++;
			})
	);
	await page.route(`**${base}/files**`, async (route) => {
		if (route.request().method() === 'GET') {
			reads++;
			return route.fulfill({ json: { result: { attachments: saved ? [saved] : [] } } });
		}
		const body = route.request().postDataJSON();
		registrations.push(body);
		if (registrations.length <= 2 || registrations.length === 5) {
			return route.fulfill({
				status: 503,
				json: { error: { code: 'unavailable', message: 'Save could not be confirmed.' } }
			});
		}
		if (registrations.length === 3) {
			return route.fulfill({
				status: 400,
				json: { error: { code: 'invalid_request', message: 'Correct the description.' } }
			});
		}
		saved = {
			...baseFile,
			id: privateId,
			scope: 'user_private',
			target_kind: 'user_private',
			title: body.title
		};
		return route.fulfill({ status: 201, json: { result: { attachment: saved } } });
	});

	await signInAsAdmin(page, [org]);
	await enterMockedOrganization(page, org.name);
	await visit(page, '/files');
	await expect(page.getByText('No files here yet')).toBeVisible();
	await page
		.locator('input[type=file]')
		.setInputFiles({ name: 'draft.docx', mimeType: mime, buffer: contents });
	const staged = page.getByTestId('staged-attachment');
	await expect(staged).toHaveAttribute('data-status', 'ready');
	const title = page.getByLabel('Title (optional)');
	const description = page.getByLabel('Description', { exact: true });
	const status = page.getByLabel('Status', { exact: true });
	const save = page.getByRole('button', { name: 'Save file', exact: true });
	const retry = page.getByRole('button', { name: 'Retry original save', exact: true });
	await title.fill('Release notes');
	await description.fill('Release\tchecklist');
	await status.selectOption('review');
	await save.click();

	await retry.click();
	await expect(title).toBeDisabled();
	await expect(description).toBeDisabled();
	await expect(retry).toBeEnabled();
	await retry.click();
	await expect(
		page.getByRole('alert').filter({ hasText: 'Correct the description.' })
	).toBeVisible();
	await expect(description).toBeEditable();
	await expect(description).toHaveValue('Release\tchecklist');
	await expect(title).toHaveValue('Release notes');
	await expect(status).toHaveValue('review');
	await expect(staged).toHaveAttribute('data-status', 'ready');
	await expect(retry).toHaveCount(0);
	await description.fill('Release checklist');
	await save.click();
	await expect(page.getByRole('heading', { name: 'Release notes' })).toBeVisible();
	expect(registrations).toHaveLength(4);
	expect(registrations.slice(1, 3)).toEqual([registrations[0], registrations[0]]);
	expect(registrations[3]).toMatchObject({
		...registrations[0],
		description: 'Release checklist',
		command_id: expect.not.stringMatching(String(registrations[0].command_id))
	});
	expect(uploads).toBe(1);

	// Discarding a held save by keyboard returns focus to the unlocked title and reloads the list.
	await page
		.locator('input[type=file]')
		.setInputFiles({ name: 'scrap.docx', mimeType: mime, buffer: contents });
	await expect(staged).toHaveAttribute('data-status', 'ready');
	await title.fill('Scrap');
	await save.click();
	await expect(title).toBeDisabled();
	const discard = page.getByRole('button', { name: 'Discard', exact: true });
	const readsBefore = reads;
	await discard.focus();
	await page.keyboard.press('Enter');
	await expect(title).toBeFocused();
	await expect(discard).toHaveCount(0);
	await expect.poll(() => reads).toBeGreaterThan(readsBefore);
});

test(
	'TASK-98.5: a replayed 404 lets the upload be replaced whatever its text',
	{ tag: '@webkit' },
	async ({ page }) => {
		const registrations: Record<string, unknown>[] = [];
		let uploads = 0;
		let reads = 0;
		let saved: Record<string, unknown> | undefined;
		await page.route(`**${base}/attachments`, (route) =>
			route.fulfill({
				status: 201,
				json: { result: { ...baseFile, upload_id: ++uploads === 1 ? uploadId : projectUploadId } }
			})
		);
		await page.route(`**${base}/files**`, async (route) => {
			if (route.request().method() === 'GET') {
				reads++;
				return route.fulfill({ json: { result: { attachments: saved ? [saved] : [] } } });
			}
			const body = route.request().postDataJSON();
			registrations.push(body);
			if (registrations.length === 1) {
				return route.fulfill({
					status: 503,
					json: { error: { code: 'unavailable', message: 'File save could not be reached.' } }
				});
			}
			if (registrations.length === 2) {
				expect(body).toEqual(registrations[0]);
				// The Office's 404 text says nothing about why; the UI must not depend on it.
				return route.fulfill({
					status: 404,
					json: { error: { code: 'not_found', message: 'Organization not found.' } }
				});
			}
			expect(body).toMatchObject({ title: 'Replacement draft', upload_id: projectUploadId });
			expect(body.command_id).not.toBe(registrations[0].command_id);
			saved = {
				...baseFile,
				id: privateId,
				scope: 'user_private',
				target_kind: 'user_private',
				title: body.title
			};
			return route.fulfill({ status: 201, json: { result: { attachment: saved } } });
		});

		await signInAsAdmin(page, [org]);
		await enterMockedOrganization(page, org.name);
		await visit(page, '/files');
		await expect(page.getByText('No files here yet')).toBeVisible();
		const fileInput = page.locator('input[type=file]');
		const upload = { name: 'draft.docx', mimeType: mime, buffer: contents };
		const title = page.getByLabel('Title (optional)');
		const staged = page.getByTestId('staged-attachment');
		const save = page.getByRole('button', { name: 'Save file', exact: true });
		const retry = page.getByRole('button', { name: 'Retry original save', exact: true });
		await fileInput.setInputFiles(upload);
		await expect(staged).toHaveAttribute('data-status', 'ready');
		await title.fill('Replacement draft');
		await save.click();

		await retry.click();
		await expect(
			page.getByRole('alert').filter({ hasText: 'Choose the file again.' })
		).toBeVisible();
		await expect(staged).toHaveCount(0);
		await expect(title).toHaveValue('Replacement draft');
		await expect(title).toBeEnabled();
		expect(reads).toBeGreaterThanOrEqual(2);

		await fileInput.setInputFiles(upload);
		await expect(staged).toHaveAttribute('data-status', 'ready');
		await save.click();
		await expect(page.getByRole('heading', { name: 'Replacement draft' })).toBeVisible();
		expect(registrations).toHaveLength(3);
		expect(uploads).toBe(2);
	}
);

test(
	'TASK-98.5: Project Files exposes only permitted write controls and keeps downloads available',
	{ tag: '@webkit' },
	async ({ page }) => {
		await signInAsAdmin(page, [org]);
		await enterMockedOrganization(page, org.name);
		await createProject(page);
		const ownId = savedProjectId;
		const otherId = projectAttachmentId;
		const ownFile = {
			...baseFile,
			id: ownId,
			title: 'Own project file',
			scope: 'shared',
			target_kind: 'project',
			target_id: projectId
		};
		await page.route(`**${base}/files**`, async (route) => {
			expect(route.request().method()).toBe('GET');
			await route.fulfill({
				json: {
					result: {
						attachments: [
							ownFile,
							{
								...ownFile,
								id: otherId,
								title: 'Other project file',
								uploaded_by_employee_id: 'person-2'
							}
						]
					}
				}
			});
		});
		await page.route(`**${base}/attachments/${otherId}`, async (route) => {
			expect(route.request().headers()['x-org-session-proof']).toBeTruthy();
			await route.fulfill({ status: 200, contentType: mime, body: contents });
		});

		await visit(page, `/projects/${projectId}/files?mock=viewer`);
		const otherRow = page
			.getByRole('listitem')
			.filter({ has: page.getByRole('heading', { name: 'Other project file', exact: true }) });
		const add = page.getByRole('heading', { name: 'Add a file' });
		const editOwn = page.getByRole('button', { name: 'Edit details for Own project file' });
		const editOther = page.getByRole('button', { name: 'Edit details for Other project file' });
		await expect(otherRow).toBeVisible();
		await expect(add).toHaveCount(0);
		await expect(page.locator('input[type=file]')).toHaveCount(0);
		await expect(editOwn).toHaveCount(0);
		await expect(editOther).toHaveCount(0);
		const download = page.waitForEvent('download');
		await otherRow.getByTestId('download-attachment').click();
		expect((await download).suggestedFilename()).toBe('draft.docx');

		await visit(page, `/projects/${projectId}/files?mock=project-files-member`);
		await expect(add).toBeVisible();
		await expect(editOwn).toBeVisible();
		await expect(editOther).toHaveCount(0);

		await visit(page, `/projects/${projectId}/files`);
		await expect(editOther).toBeEnabled();
		const attemptedWrites: string[] = [];
		page.on('request', (request) => {
			const path = new URL(request.url()).pathname;
			if (request.method() !== 'GET' && /\/(?:files|attachments)(?:\/|$)/.test(path)) {
				attemptedWrites.push(path);
			}
		});
		async function changeAccess(mode: string, notify: boolean, waitForRead = false) {
			await page.evaluate(
				async ({ mode, notify, waitForRead }) => {
					const url = new URL(window.location.href);
					url.searchParams.set('mock', mode);
					window.history.replaceState(window.history.state, '', url);
					const read = waitForRead
						? new Promise<void>((complete) => {
								window.addEventListener(
									'mock-project-files-access-read',
									() => requestAnimationFrame(() => complete()),
									{ once: true }
								);
							})
						: undefined;
					if (notify) window.dispatchEvent(new Event('mock-project-files-access-changed'));
					await read;
				},
				{ mode, notify, waitForRead }
			);
		}

		const retryAccess = page.getByRole('button', { name: 'Retry access check' });
		const saveChanges = page.getByRole('button', { name: 'Save changes', exact: true });
		await editOther.click();
		await page.getByLabel('Title', { exact: true }).fill('Attempted update');
		await page.getByLabel('Description', { exact: true }).fill('Unsaved project details');
		await changeAccess('project-files-access-unavailable', false);
		await saveChanges.click();
		await expect(retryAccess).toBeEnabled();
		await expect(saveChanges).toBeDisabled();
		await expect(page.getByLabel('Title', { exact: true })).toHaveValue('Attempted update');
		await expect(page.getByLabel('Description', { exact: true })).toHaveValue(
			'Unsaved project details'
		);
		expect(attemptedWrites).toEqual([]);
		await changeAccess('', false);
		await retryAccess.focus();
		await retryAccess.press('Enter');
		await expect(saveChanges).toBeEnabled();
		await expect(page.getByLabel('Title', { exact: true })).toHaveValue('Attempted update');
		await expect(page.getByLabel('Title', { exact: true })).toBeFocused();

		await changeAccess('viewer', false);
		await saveChanges.click();
		await expect(page.getByRole('heading', { name: 'Edit file details' })).toHaveCount(0);
		await expect(editOther).toHaveCount(0);

		await changeAccess('project-files-member', true);
		await expect(page.getByRole('button', { name: 'Choose file' })).toBeEnabled();
		await expect(editOwn).toBeEnabled();
		await expect(editOther).toHaveCount(0);
		await page.getByLabel('Title (optional)').fill('Binder');
		await changeAccess('project-files-member,project-files-access-timeout', false);
		const upload = { name: 'draft.docx', mimeType: mime, buffer: contents };
		await page.locator('input[type=file]').setInputFiles(upload);
		const staged = page.getByTestId('staged-attachment');
		await expect(staged).toHaveAttribute('data-status', 'error');
		await expect(page.getByLabel('Title (optional)')).toHaveValue('Binder');
		await expect(retryAccess).toBeEnabled();
		expect(attemptedWrites).toEqual([]);

		await page.route(`**${base}/attachments`, (route) =>
			route.fulfill({ status: 201, json: { result: { ...baseFile, upload_id: projectUploadId } } })
		);
		await changeAccess('project-files-member', false);
		await retryAccess.click();
		await page.getByRole('button', { name: 'Retry draft.docx' }).click();
		await expect(staged).toHaveAttribute('data-status', 'ready');
		await expect(page.getByLabel('Title (optional)')).toHaveValue('Binder');

		await page.getByRole('button', { name: 'Remove draft.docx' }).click();
		await expect(staged).toHaveCount(0);
		await changeAccess('viewer', false);
		await page.locator('input[type=file]').setInputFiles(upload);
		await expect(add).toHaveCount(0);
		await expect(staged).toHaveCount(0);
		expect(attemptedWrites).toEqual([expect.stringMatching(/\/attachments$/)]);

		await changeAccess('project-files-member', true);
		await expect(editOwn).toBeEnabled();
		await changeAccess('viewer', true);
		await expect(editOwn).toHaveCount(0);
		await expect(add).toHaveCount(0);
		await expect(otherRow.getByTestId('download-attachment')).toBeVisible();
		await shot(page, 'project-files-live-read-only');

		await visit(
			page,
			`/projects/${projectId}/files?mock=project-files-member,project-files-access-retry`
		);
		await expect(editOwn).toBeEnabled();
		await changeAccess('viewer', true);
		await expect(editOwn).toHaveCount(0);
		await expect(otherRow.getByTestId('download-attachment')).toBeVisible();

		const archivedBadge = page.getByTestId('project-header').getByText('Archived', { exact: true });
		const archivedNotice = page.getByText('Attachments pilot is archived.', { exact: false });
		await visit(page, `/projects/${projectId}/files?mock=project-files-archived`);
		await expect(archivedBadge).toBeVisible();
		await expect(archivedNotice).toBeVisible();
		await expect(otherRow).toBeVisible();
		await expect(add).toHaveCount(0);
		await expect(editOwn).toHaveCount(0);
		await changeAccess('project-files-member,project-files-unarchived', true);
		await expect(add).toBeVisible();
		await expect(editOwn).toBeEnabled();
		await expect(editOther).toHaveCount(0);
		await expect(archivedBadge).toHaveCount(0);
		await expect(archivedNotice).toHaveCount(0);
		await shot(page, 'project-files-live-unarchived');

		const title = page.getByLabel('Title (optional)');
		const description = page.getByLabel('Description', { exact: true });
		const choose = page.getByRole('button', { name: 'Choose file' });
		await title.fill('Keep the active draft');
		await description.fill('Keep the staged file details');
		for (const mode of [
			'project-files-archived',
			'project-files-archived,project-files-unarchived'
		]) {
			await changeAccess(mode, true, true);
			await expect(archivedBadge).toHaveCount(0);
			await expect(choose).toBeEnabled();
			await expect(editOwn).toBeEnabled();
			await expect(title).toHaveValue('Keep the active draft');
			await expect(description).toHaveValue('Keep the staged file details');
		}

		const writesBeforeStaleCheck = attemptedWrites.length;
		await changeAccess('project-files-archived', false);
		await page.locator('input[type=file]').setInputFiles(upload);
		await expect(staged).toHaveAttribute('data-status', 'error');
		await expect(retryAccess).toBeEnabled();
		await expect(title).toHaveValue('Keep the active draft');
		await expect(description).toHaveValue('Keep the staged file details');
		expect(attemptedWrites).toHaveLength(writesBeforeStaleCheck);
		await changeAccess('project-files-member,project-files-unarchived', false);
		await retryAccess.click();
		await page.getByRole('button', { name: 'Retry draft.docx' }).click();
		await expect(staged).toHaveAttribute('data-status', 'ready');
		await expect(title).toHaveValue('Keep the active draft');
		expect(attemptedWrites).toHaveLength(writesBeforeStaleCheck + 1);

		await changeAccess(
			'project-files-member,project-files-unarchived,project-files-older-membership',
			false
		);
		await page.getByRole('button', { name: 'Save file', exact: true }).click();
		await expect(retryAccess).toBeEnabled();
		await expect(title).toHaveValue('Keep the active draft');
		await expect(staged).toHaveAttribute('data-status', 'ready');
		expect(attemptedWrites).toHaveLength(writesBeforeStaleCheck + 1);

		await changeAccess('project-files-rearchived', true, true);
		await expect(archivedBadge).toBeVisible();
		await expect(add).toHaveCount(0);
		await changeAccess('project-files-member,project-files-unarchived', true, true);
		await expect(archivedBadge).toBeVisible();
		await expect(archivedNotice).toBeVisible();
		await expect(add).toHaveCount(0);
		await expect(editOwn).toHaveCount(0);
		await expect(otherRow.getByTestId('download-attachment')).toBeVisible();

		// On entry the loaded frame is newer than the first access reply.
		await visit(
			page,
			`/projects/${projectId}/files?mock=project-files-member,project-files-unarchived,project-files-older-access`
		);
		await expect(choose).toBeEnabled();
		await expect(editOwn).toBeEnabled();
		await expect(archivedBadge).toHaveCount(0);
	}
);

test('TASK-340: keyboard paging and saving keep focus on a control and announce the page', async ({
	page
}) => {
	const file = (n: number) => ({
		...baseFile,
		id: `0193a5c0-0000-7000-8000-0000000001${n}0`,
		scope: 'user_private',
		target_kind: 'user_private',
		title: `File ${n}`
	});
	await page.route(`**${base}/attachments`, (route) =>
		route.fulfill({ status: 201, json: { result: { ...baseFile, upload_id: uploadId } } })
	);
	await page.route(`**${base}/files**`, async (route) => {
		if (route.request().method() !== 'GET') {
			return route.fulfill({ status: 201, json: { result: { attachment: file(3) } } });
		}
		const second = new URL(route.request().url()).searchParams.get('cursor') === 'page-2';
		return route.fulfill({
			json: {
				result: second
					? { attachments: [file(2)] }
					: { attachments: [file(1)], next_cursor: 'page-2' }
			}
		});
	});
	await signInAsAdmin(page, [org]);
	await enterMockedOrganization(page, org.name);
	await visit(page, '/files');
	const pages = page.getByRole('navigation', { name: 'File pages' });
	await pages.getByRole('button', { name: 'Next' }).focus();
	await page.keyboard.press('Enter');
	await expect(page.getByRole('heading', { name: 'File 2' })).toBeVisible();
	await expect(page.getByRole('status').filter({ hasText: 'Page 2 of files' })).toBeAttached();
	await expect(pages.getByRole('button', { name: 'Previous' })).toBeFocused();

	await page
		.locator('input[type=file]')
		.setInputFiles({ name: 'draft.docx', mimeType: mime, buffer: contents });
	await expect(page.getByTestId('staged-attachment')).toHaveAttribute('data-status', 'ready');
	await page.getByRole('button', { name: 'Save file', exact: true }).focus();
	await page.keyboard.press('Enter');
	await expect(page.getByRole('status').filter({ hasText: 'Saved File 3.' })).toBeFocused();
});
