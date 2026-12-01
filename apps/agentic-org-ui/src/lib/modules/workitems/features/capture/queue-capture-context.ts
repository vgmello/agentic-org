import { getContext, onDestroy, setContext } from 'svelte';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import type { CaptureDraft } from './capture-draft.svelte';
import { createQueueCaptureAttempts } from './queue-capture-attempts';

export type WorkQueueCaptureAttempts = ReturnType<typeof createQueueCaptureAttempts<CaptureDraft>>;
const contextKey = Symbol('Work queue capture attempts');

export function provideWorkQueueCaptureAttempts(organizationId: () => string) {
	const attempts = createQueueCaptureAttempts<CaptureDraft>(() => ({
		organizationId: organizationId(),
		generation: appSession.sessionGeneration
	}));
	const stop = appSession.onSessionEnded(attempts.clear);
	onDestroy(() => {
		stop();
		attempts.clear();
	});
	return setContext(contextKey, attempts);
}

export function useWorkQueueCaptureAttempts(): WorkQueueCaptureAttempts | undefined {
	return getContext(contextKey);
}

export function reserveCaptureWrite(
	owner: CaptureDraft,
	orgId: string,
	projectId: string | null,
	attached: () => boolean,
	queueAttempts?: WorkQueueCaptureAttempts
) {
	if (!attached()) return;
	const lease = queueAttempts?.hold(orgId, projectId, owner);
	if (queueAttempts && !lease) return;
	return {
		owner,
		orgId,
		attached,
		current: lease?.owns ?? attached,
		preserveChecklist(taskRef: string, steps: string[]) {
			if (!lease || steps.length === 0) return false;
			owner.preserveChecklist(taskRef, steps);
			return true;
		},
		saved(message: string) {
			lease?.release();
			if (attached()) return true;
			owner.completeWhileAway(message);
			return false;
		}
	};
}
