import { getContext, onDestroy, setContext } from 'svelte';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { provideWorkCaptureAttempts } from './capture/queue-capture-context';
import type { WorkCommentSubmission } from './detail/work-comment-submission.svelte';
import { createWorkDraftRegistry } from './work-draft-registry';

type WorkCommentSubmissions = ReturnType<typeof createWorkDraftRegistry<WorkCommentSubmission>>;
const commentKey = Symbol('Work comment submissions');

export function provideWorkDrafts(organizationId: () => string) {
	const capture = provideWorkCaptureAttempts(organizationId);
	const comments = createWorkDraftRegistry<WorkCommentSubmission>(() => ({
		organizationId: organizationId(),
		generation: appSession.sessionGeneration
	}));
	setContext(commentKey, comments);
	const stop = appSession.onSessionEnded(comments.clear);
	onDestroy(() => {
		stop();
		comments.clear();
	});
	return {
		sync() {
			capture.sync();
			comments.sync();
		}
	};
}

export function useWorkCommentSubmissions(): WorkCommentSubmissions | undefined {
	return getContext(commentKey);
}
