import { afterEach, describe, expect, it, vi } from 'vitest';
import type { StagedAttachment } from '$lib/components/attachments/model';
import { WorkCommentSubmission } from './work-comment-submission.svelte';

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
