import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CaptureDraft } from './capture/capture-draft.svelte';
import type { WorkCommentSubmission } from './detail/work-comment-submission.svelte';

const component = vi.hoisted(() => ({
	contexts: new Map<unknown, unknown>(),
	destroyers: [] as (() => void)[]
}));
const session = vi.hoisted(() => ({
	generation: 1,
	ended: new Set<(caller: string | undefined) => void>()
}));

vi.mock('svelte', async (importOriginal) => ({
	...(await importOriginal<typeof import('svelte')>()),
	setContext: <T>(key: unknown, value: T) => {
		component.contexts.set(key, value);
		return value;
	},
	getContext: (key: unknown) => component.contexts.get(key),
	onDestroy: (fn: () => void) => {
		component.destroyers.push(fn);
	}
}));

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		get sessionGeneration() {
			return session.generation;
		},
		onSessionEnded(listener: (caller: string | undefined) => void) {
			session.ended.add(listener);
			return () => session.ended.delete(listener);
		}
	}
}));

import { useWorkCaptureAttempts } from './capture/queue-capture-context';
import { provideWorkDrafts, useWorkCommentSubmissions } from './work-drafts-context';

const captureDraft = () => ({ clearFiles: vi.fn() }) as unknown as CaptureDraft;
const commentDraft = () => ({ clearFiles: vi.fn() }) as unknown as WorkCommentSubmission;

function provide(organizationId = 'org-1') {
	const drafts = provideWorkDrafts(() => organizationId);
	return { drafts, capture: useWorkCaptureAttempts()!, comments: useWorkCommentSubmissions()! };
}

function endSession() {
	for (const listener of [...session.ended]) listener('instance-1:account-1');
}

beforeEach(() => {
	component.contexts.clear();
	component.destroyers.length = 0;
	session.ended.clear();
	session.generation = 1;
});

describe('provideWorkDrafts', () => {
	it('clears both the capture and the comment drafts when the session ends', () => {
		const { capture, comments } = provide();
		const parked = captureDraft();
		const comment = commentDraft();
		capture.hold('org-1', 'project-1', parked);
		comments.hold('org-1', 'task-1', comment);
		expect(session.ended.size).toBe(2);

		endSession();

		expect(parked.clearFiles).toHaveBeenCalledOnce();
		expect(comment.clearFiles).toHaveBeenCalledOnce();
		expect(capture.get('org-1', 'project-1')).toBeUndefined();
		expect(comments.get('org-1', 'task-1')).toBeUndefined();
	});

	it('stops listening and clears both registries when the shell unmounts', () => {
		const { capture, comments } = provide();
		const parked = captureDraft();
		const comment = commentDraft();
		capture.hold('org-1', null, parked);
		comments.hold('org-1', 'task-1', comment);

		for (const destroy of component.destroyers) destroy();

		expect(session.ended.size).toBe(0);
		expect(parked.clearFiles).toHaveBeenCalledOnce();
		expect(comment.clearFiles).toHaveBeenCalledOnce();
		expect(capture.contains(parked)).toBe(false);
		expect(comments.contains(comment)).toBe(false);
	});

	it('drops both registries when the organization or session generation changes on sync', () => {
		let organizationId = 'org-1';
		const drafts = provideWorkDrafts(() => organizationId);
		const capture = useWorkCaptureAttempts()!;
		const comments = useWorkCommentSubmissions()!;
		const parked = captureDraft();
		const comment = commentDraft();
		capture.hold('org-1', null, parked);
		comments.hold('org-1', 'task-1', comment);

		drafts.sync();
		expect(parked.clearFiles).not.toHaveBeenCalled();
		organizationId = 'org-2';
		drafts.sync();
		expect(parked.clearFiles).toHaveBeenCalledOnce();
		expect(comment.clearFiles).toHaveBeenCalledOnce();

		const next = commentDraft();
		comments.hold('org-2', 'task-1', next);
		session.generation = 2;
		drafts.sync();
		expect(next.clearFiles).toHaveBeenCalledOnce();
	});
});
