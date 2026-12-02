import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { StagedAttachment } from '$lib/components/attachments/model';
import type { AttachmentView, RegisterFileInput } from '$lib/platform/http/attachments';

const api = vi.hoisted(() => ({
	listFiles: vi.fn(),
	registerFile: vi.fn(),
	updateFile: vi.fn()
}));
vi.mock('$lib/platform/http/attachments', () => api);

const session = vi.hoisted(() => ({ ids: 0, ended: new Set<() => void>() }));
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		state: { kind: 'signed-in' },
		hasSessionPair: true,
		boot: async () => {},
		newOperationId: () => `op-${++session.ids}`,
		onSessionEnded(listener: () => void) {
			session.ended.add(listener);
			return () => session.ended.delete(listener);
		}
	}
}));

import { drafts } from '$lib/platform/auth/draft-registry';
import { FilesSave, type FilesSaveView } from './files-save.svelte';

const ready: StagedAttachment = {
	localId: 'local-1',
	filename: 'plan.pdf',
	mimeType: 'application/pdf',
	byteCount: 10,
	status: 'ready',
	uploadId: 'upload-1'
};

function file(overrides: Partial<AttachmentView> = {}) {
	return {
		id: 'file-1',
		filename: 'plan.pdf',
		title: 'Plan',
		artifact_status: 'final',
		scope: 'shared',
		target_kind: 'project',
		target_id: 'project-1',
		uploaded_by_employee_id: 'person-1',
		...overrides
	} as AttachmentView;
}

const timeout = { source: 'api', code: 'timeout', message: 'The Office did not answer in time.' };

function deferred<T>() {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((done) => (resolve = done));
	return { promise, resolve };
}

const settle = () => new Promise((done) => setTimeout(done, 0));
const signalOf = (call: unknown[] | undefined) => call?.at(-1) as AbortSignal;

const opened: FilesSave[] = [];

function workspace(view: Partial<FilesSaveView> = {}) {
	const field = { clear: vi.fn() };
	const editFinished = vi.fn(async () => {});
	const save = new FilesSave({
		organizationId: 'org-1',
		checkingAccess: false,
		readOnly: false,
		field,
		editFinished,
		...view
	});
	opened.push(save);
	return { save, field, editFinished };
}

/** Adds a project file and lets the Office leave its save unconfirmed, so the registration is held. */
async function heldRegistration(view: Partial<FilesSaveView> = {}) {
	const opened = workspace({
		projectId: 'project-1',
		projectWriter: { employeeId: 'person-1', owner: true },
		...view
	});
	opened.save.staged = [ready];
	api.registerFile.mockRejectedValueOnce(timeout);
	await opened.save.submit();
	return opened;
}

beforeEach(() => {
	vi.resetAllMocks();
	session.ended.clear();
	session.ids = 0;
	api.listFiles.mockResolvedValue({ attachments: [] });
});

afterEach(() => opened.splice(0).forEach((save) => save.dispose()));

describe('FilesSave', () => {
	it('aborts a superseded page read and ignores its late answer', async () => {
		const first = deferred<unknown>();
		api.listFiles
			.mockReturnValueOnce(first.promise)
			.mockResolvedValueOnce({ attachments: [file({ id: 'file-2' })] });
		const { save } = workspace({ projectId: 'project-1' });

		await save.changePage('cursor-2');
		first.resolve({ attachments: [file()] });
		await settle();

		expect(signalOf(api.listFiles.mock.calls[0]).aborted).toBe(true);
		expect(api.listFiles.mock.calls[1]?.[1]).toMatchObject({ cursor: 'cursor-2' });
		expect(save.files.data?.attachments.map((shown) => shown.id)).toEqual(['file-2']);
	});

	it.each([
		['the workspace is torn down', (save: FilesSave) => save.dispose()],
		['the session ends', () => session.ended.forEach((ended) => ended())]
	])('aborts the save in flight when %s and ignores its answer', async (_, end) => {
		const reply = deferred<AttachmentView>();
		api.registerFile.mockReturnValueOnce(reply.promise);
		const { save, field } = workspace();
		save.staged = [ready];
		await settle();

		const saving = save.submit();
		end(save);
		reply.resolve(file({ scope: 'user_private', target_kind: 'user_private' }));
		await saving;

		expect(signalOf(api.registerFile.mock.calls[0]).aborted).toBe(true);
		expect(field.clear).not.toHaveBeenCalled();
		expect(save.notice).toBe('');
		expect(api.listFiles).toHaveBeenCalledOnce();
	});

	it('holds an unconfirmed registration and replays it with its original command_id', async () => {
		const { save, field } = await heldRegistration();
		const sent = api.registerFile.mock.calls[0]?.[1] as RegisterFileInput;
		expect(save.pendingRegistration).toBe(sent);
		expect(save.inputsLocked).toBe(true);
		expect(save.error).toBe(timeout.message);

		api.registerFile.mockResolvedValueOnce(file());
		await save.submit();

		expect(api.registerFile.mock.calls[1]?.[1]).toBe(sent);
		expect(sent).toMatchObject({
			command_id: 'op-1',
			target_id: 'project-1',
			upload_id: 'upload-1'
		});
		expect(save.pendingRegistration).toBeUndefined();
		expect(field.clear).toHaveBeenCalledOnce();
		expect(save.notice).toBe('Saved Plan.');
	});

	it('asks before leaving while a registration is held, until the workspace is disposed', async () => {
		workspace();
		expect(drafts.hasUnsavedText()).toBe(false);
		const { save } = await heldRegistration();
		expect(drafts.hasUnsavedText()).toBe(true);
		// Leave prompts only: the SIGN-15 editable-page copy stays unchanged.
		expect(drafts.hasEditable()).toBe(false);
		save.dispose();
		expect(drafts.hasUnsavedText()).toBe(false);
	});

	it('discards a held registration, unlocks the form and reloads the list', async () => {
		const { save, field } = await heldRegistration();

		await save.discardHeld();

		expect(save.pendingRegistration).toBeUndefined();
		expect(save.inputsLocked).toBe(false);
		expect(field.clear).toHaveBeenCalledOnce();
		expect(api.listFiles).toHaveBeenCalledTimes(2);
		expect(drafts.hasUnsavedText()).toBe(false);
	});

	it('drops a replay refused because its upload is gone once the writer is confirmed, and reloads', async () => {
		const recheckProjectWriter = vi.fn(async () => ({ employeeId: 'person-1', owner: true }));
		const { save, field } = await heldRegistration({ recheckProjectWriter });
		api.registerFile.mockRejectedValueOnce({
			source: 'api',
			code: 'not_found',
			message: 'attachment not found',
			status: 404
		});

		await save.submit();

		expect(recheckProjectWriter).toHaveBeenCalledTimes(3);
		expect(save.pendingRegistration).toBeUndefined();
		expect(field.clear).toHaveBeenCalledOnce();
		expect(save.error).toBe('The uploaded file is no longer available. Choose the file again.');
		expect(api.listFiles).toHaveBeenCalledTimes(2);
	});

	it('drops a replay the Office refused for good but keeps the chosen upload', async () => {
		const { save, field } = await heldRegistration();
		api.registerFile.mockRejectedValueOnce({
			source: 'api',
			code: 'not_authorized',
			message: 'You cannot add files to this project.',
			status: 403
		});

		await save.submit();

		expect(save.pendingRegistration).toBeUndefined();
		expect(save.error).toBe('You cannot add files to this project.');
		expect(field.clear).not.toHaveBeenCalled();
		expect(api.listFiles).toHaveBeenCalledOnce();
	});

	it('ends an unconfirmed private edit after reloading and asks for a review', async () => {
		const { save, editFinished } = workspace();
		const privateFile = file({ scope: 'user_private', target_kind: 'user_private' });
		expect(save.edit(privateFile)).toBe(true);
		save.title = 'Plan v2';
		api.updateFile.mockRejectedValueOnce(timeout);

		await save.submit();

		expect(api.listFiles).toHaveBeenCalledTimes(2);
		expect(editFinished).toHaveBeenCalledOnce();
		expect(save.editing).toBeUndefined();
		expect(save.error).toBe(
			'Save could not be confirmed. Reopen the file to review its latest details before editing again.'
		);
	});

	it('retries an unchanged failed edit with the same command_id and a changed one with a new id', async () => {
		const { save } = workspace({
			projectId: 'project-1',
			projectWriter: { employeeId: 'person-1', owner: true }
		});
		save.edit(file());
		save.title = 'Plan v2';
		const limited = { source: 'api', code: 'rate_limited', message: 'Slow down.' };
		api.updateFile.mockRejectedValue(limited);

		await save.submit();
		await save.submit();
		save.title = 'Plan v3';
		await save.submit();

		const ids = api.updateFile.mock.calls.map((call) => call[2].command_id);
		expect(ids).toEqual(['op-1', 'op-1', 'op-2']);
		expect(save.error).toBe('Slow down.');
	});
});
