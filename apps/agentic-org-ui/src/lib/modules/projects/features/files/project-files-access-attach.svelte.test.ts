// @vitest-environment vitest-client-environment
// The `{@attach}` observer under Svelte's client runtime, where its effect tracks what it reads.
import { flushSync } from 'svelte';
import { expect, it, vi } from 'vitest';
import type { ProjectFrameContext } from '$lib/platform/workspace/project-frame';
import type { ProjectDetail } from '../../types';

const fileAccess = vi.hoisted(() => vi.fn<(o: string, p: string, s: AbortSignal) => unknown>());

class FakeSession {
	state = $state.raw<{ kind: string; reauth?: string }>({ kind: 'signed-in' });
}
const session = new FakeSession();

vi.mock('../../api', () => ({
	projectsApi: {
		fileAccess: (organizationId: string, projectId: string, signal: AbortSignal) => {
			// Like projectsApi, the read consults the session state before its first await.
			void session.state;
			return fileAccess(organizationId, projectId, signal);
		}
	},
	watchProjectFilesAccess: () => () => {}
}));

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		sessionGeneration: 1,
		hasSessionPair: true,
		// `isAfter` comes from organization/live, whose live-state registers for session end on import.
		onSessionEnded: () => () => {}
	}
}));

import { ProjectFilesAccess } from './project-files-access.svelte';

it('starts one access read however often the session state changes', () => {
	fileAccess.mockReturnValue(new Promise(() => {}));
	const project = $state({ id: 'project-1', archived: false, viewer: { files: undefined } });
	const frame = { organizationId: 'org-1', projectId: 'project-1', project };
	const access = new ProjectFilesAccess(frame as unknown as ProjectFrameContext<ProjectDetail>);
	const attachment = access.observer;
	// Svelte runs an `{@attach}` inside its own effect.
	const stop = $effect.root(() => {
		$effect(() => attachment?.({} as Element));
	});
	flushSync();
	for (const reauth of ['session_ended', 'session_ended', undefined]) {
		session.state = { kind: 'signed-in', ...(reauth ? { reauth } : {}) };
		flushSync();
	}
	expect(fileAccess).toHaveBeenCalledOnce();
	expect(fileAccess.mock.calls[0][2].aborted).toBe(false);
	stop();
	expect(fileAccess.mock.calls[0][2].aborted).toBe(true);
});
