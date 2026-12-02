import { getContext, onDestroy, setContext } from 'svelte';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import type { CaptureDraft } from './capture-draft.svelte';
import type { ChecklistRemainder } from './capture-helpers';
import type { TaskType } from '../../types';
import { createWorkDraftRegistry } from '../work-draft-registry';

export type WorkCaptureAttempts = ReturnType<typeof createWorkDraftRegistry<CaptureDraft>>;
const contextKey = Symbol('Work capture attempts');

export function provideWorkCaptureAttempts(organizationId: () => string) {
	const attempts = createWorkDraftRegistry<CaptureDraft>(() => ({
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

export function useWorkCaptureAttempts(): WorkCaptureAttempts | undefined {
	return getContext(contextKey);
}

export function reserveCaptureWrite(
	owner: CaptureDraft,
	orgId: string,
	key: string | null | undefined,
	attached: () => boolean,
	attempts?: WorkCaptureAttempts,
	oncreated?: (created: { id: string; ref: string; type: TaskType }) => void
) {
	if (!attached()) return;
	const lease = key === undefined ? undefined : attempts?.hold(orgId, key, owner);
	if (key !== undefined && !lease) return;
	return {
		owner,
		orgId,
		attached,
		current: lease?.owns ?? attached,
		/** The item exists, so a dialog that still shows it reports the creation before recovery. */
		preserveChecklist({ id, ref }: { id: string; ref: string }, remainder: ChecklistRemainder) {
			if (
				(!lease && !attached()) ||
				(!remainder.steps.length && !remainder.unconfirmedStep && !remainder.rejectedStep)
			)
				return false;
			if (attached()) oncreated?.({ id, ref, type: owner.type });
			owner.preserveChecklist(ref, remainder);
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
