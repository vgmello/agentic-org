import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { StagedAttachment } from '$lib/components/attachments/model';

const component = vi.hoisted(() => ({ contexts: new Map<unknown, unknown>() }));
const session = vi.hoisted(() => ({ ids: 0, generation: 1, ended: new Set<() => void>() }));
const api = vi.hoisted(() => ({ comment: vi.fn() }));
const toast = vi.hoisted(() => ({ success: vi.fn() }));

vi.mock('svelte', async (importOriginal) => ({
	...(await importOriginal<typeof import('svelte')>()),
	setContext: <T>(key: unknown, value: T) => {
		component.contexts.set(key, value);
		return value;
	},
	getContext: (key: unknown) => component.contexts.get(key),
	onDestroy: () => {}
}));
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		get sessionGeneration() {
			return session.generation;
		},
		newOperationId: () => `op-${++session.ids}`,
		onSessionEnded(listener: () => void) {
			session.ended.add(listener);
			return () => session.ended.delete(listener);
		}
	}
}));
vi.mock('../../api', () => ({ workItemsApi: api }));
vi.mock('svelte-sonner', () => ({ toast }));

import { provideWorkDrafts, useWorkCommentSubmissions } from '../work-drafts-context';
import { WorkCommentComposer, WorkCommentSubmission } from './work-comment-submission.svelte';

const staged = (id: string): StagedAttachment => ({
	localId: id,
	filename: `${id}.png`,
	mimeType: 'image/png',
	byteCount: 10,
	previewUrl: `blob:${id}`,
	status: 'ready',
	uploadId: `upload-${id}`
});

afterEach(() => {
	vi.restoreAllMocks();
});

describe('WorkCommentSubmission', () => {
	it('reports a save only to the view that currently shows the comment', () => {
		const submission = new WorkCommentSubmission();
		expect(submission.notifySaved()).toBe(false);

		const earlier = vi.fn(() => true);
		const later = vi.fn(() => false);
		const earlierView = submission.observeSaved(earlier);
		const laterView = submission.observeSaved(later);

		expect(earlierView.owns()).toBe(false);
		expect(laterView.owns()).toBe(true);
		expect(submission.notifySaved()).toBe(false);
		expect(later).toHaveBeenCalledOnce();
		expect(earlier).not.toHaveBeenCalled();
	});

	it('ignores a release from a view that was already replaced', () => {
		const submission = new WorkCommentSubmission();
		const earlierView = submission.observeSaved(() => true);
		const later = vi.fn(() => true);
		const laterView = submission.observeSaved(later);

		expect(earlierView.release()).toBe(false);
		expect(submission.notifySaved()).toBe(true);
		expect(laterView.release()).toBe(true);
		expect(laterView.owns()).toBe(false);
		expect(laterView.release()).toBe(false);
		expect(submission.notifySaved()).toBe(false);
		expect(later).toHaveBeenCalledOnce();
	});

	it('drops the attempt and recovery and releases their previews when its files are cleared', () => {
		const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
		const submission = new WorkCommentSubmission();
		const files = [staged('one'), { ...staged('two'), previewUrl: undefined }];
		submission.attempt = {
			taskId: 'task-1',
			body: 'Looks good',
			draftBody: 'Looks good',
			attachmentIds: ['upload-one'],
			files,
			operationId: 'op-1'
		};
		submission.recovery = { body: 'Looks good', files, message: 'Not confirmed.' };
		submission.attemptError = 'Not confirmed.';
		submission.busy = true;

		submission.clearFiles();
		expect(revoke).toHaveBeenCalledExactlyOnceWith('blob:one');
		expect(submission.attempt).toBeUndefined();
		expect(submission.recovery).toBeUndefined();
		expect(submission.attemptError).toBeUndefined();
		expect(submission.busy).toBe(false);

		submission.clearFiles();
		expect(revoke).toHaveBeenCalledOnce();
	});
});

describe('WorkCommentComposer', () => {
	const owner = { taskId: 'task-1', scope: 'scope-1' };
	let held: NonNullable<ReturnType<typeof useWorkCommentSubmissions>>;

	beforeEach(() => {
		vi.resetAllMocks();
		component.contexts.clear();
		session.ended.clear();
		session.ids = 0;
		session.generation = 1;
		provideWorkDrafts(() => 'org-1');
		held = useWorkCommentSubmissions()!;
	});

	function compose() {
		const field = { clear: vi.fn() };
		const view = {
			organizationId: 'org-1',
			isDraftIdeation: false,
			stale: false,
			canComment: true,
			field,
			isCurrentComment: vi.fn(() => true),
			onsharedchanged: vi.fn()
		};
		return { composer: new WorkCommentComposer(view, owner, held), view, field };
	}

	function deferred() {
		let resolve!: () => void;
		const promise = new Promise<void>((done) => (resolve = done));
		return { promise, resolve };
	}

	it('retries an unconfirmed comment with its original operation ID, then clears the draft', async () => {
		const { composer, view, field } = compose();
		composer.setBody('Ship it');
		api.comment.mockRejectedValueOnce({ source: 'api', code: 'timeout', message: 'Timed out.' });

		await composer.post();
		expect(composer.attempt?.draftBody).toBe('Ship it');
		expect(composer.error).toBe(
			'Comment not confirmed. Retry this comment to recover the original result.'
		);

		await composer.post();
		const operationIds = api.comment.mock.calls.map((call) => call[3].operationId);
		expect(operationIds).toEqual(['op-1', 'op-1']);
		expect(composer.attempt).toBeUndefined();
		expect(composer.body).toBe('');
		expect(field.clear).toHaveBeenCalledOnce();
		expect(toast.success).toHaveBeenCalledExactlyOnceWith('Shared comment posted.');
		expect(view.onsharedchanged).toHaveBeenCalledExactlyOnceWith(owner);
	});

	it('keeps a comment whose attachment the Office lost for recovery, also after its form unmounts', async () => {
		const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
		const { composer } = compose();
		composer.setBody('See the screenshot');
		composer.setFiles([staged('one')]);
		api.comment.mockRejectedValueOnce({
			source: 'api',
			code: 'not_found',
			message: 'attachment not found',
			unavailableAttachmentId: 'upload-one'
		});

		await composer.post();
		expect(composer.attempt).toBeUndefined();
		expect(composer.body).toBe('See the screenshot');
		expect(composer.files).toMatchObject([{ status: 'error', error: 'Attachment unavailable.' }]);
		expect(composer.error).toBe('Retry or remove the unavailable attachment before saving.');

		composer.setFiles([...composer.files, { ...staged('two'), status: 'uploading' }]);
		composer.dispose();
		expect(revoke).toHaveBeenCalledWith('blob:two');
		const next = compose().composer;
		expect(next.body).toBe('See the screenshot');
		expect(next.files).toMatchObject([
			{ status: 'error', previewUrl: undefined },
			{ status: 'error', error: 'Upload interrupted. Retry to upload.', previewUrl: undefined }
		]);
	});

	it('ignores a post that answers after the session ended', async () => {
		const reply = deferred();
		api.comment.mockReturnValueOnce(reply.promise);
		const { composer, view, field } = compose();
		composer.setBody('Late');

		const posting = composer.post();
		session.generation++;
		session.ended.forEach((ended) => ended());
		reply.resolve();
		await posting;

		expect(composer.attempt).toBeUndefined();
		expect(field.clear).not.toHaveBeenCalled();
		expect(toast.success).not.toHaveBeenCalled();
		expect(view.onsharedchanged).not.toHaveBeenCalled();
	});

	it('lands a post that answers after its form unmounted in the form shown next', async () => {
		const reply = deferred();
		api.comment.mockReturnValueOnce(reply.promise);
		const first = compose();
		first.composer.setBody('Posted while away');

		const posting = first.composer.post();
		first.composer.dispose();
		const next = compose();
		expect(next.composer.attempt?.draftBody).toBe('Posted while away');
		reply.resolve();
		await posting;

		expect(next.composer.attempt).toBeUndefined();
		expect(next.view.onsharedchanged).toHaveBeenCalledExactlyOnceWith(owner);
		expect(first.view.onsharedchanged).not.toHaveBeenCalled();
		expect(toast.success).not.toHaveBeenCalled();
		expect(held.contains(next.composer.submission)).toBe(false);
	});
});
