import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ProjectFrameContext } from '$lib/platform/workspace/project-frame';
import type { Position } from '$lib/proto';
import type { ProjectDetail, ProjectFileAccess } from '../../types';

type Writer = NonNullable<ProjectDetail['viewer']['files']>;
type OnInvalidated = (position?: Position) => void;

const api = vi.hoisted(() => ({
	fileAccess:
		vi.fn<(organizationId: string, projectId: string, signal: AbortSignal) => Promise<unknown>>(),
	watch:
		vi.fn<
			(
				organizationId: string,
				position: Position | undefined,
				onInvalidated: OnInvalidated
			) => () => void
		>()
}));

vi.mock('../../api', () => ({
	projectsApi: {
		fileAccess: (organizationId: string, projectId: string, signal: AbortSignal) =>
			api.fileAccess(organizationId, projectId, signal)
	},
	watchProjectFilesAccess: (
		organizationId: string,
		position: Position | undefined,
		onInvalidated: OnInvalidated
	) => api.watch(organizationId, position, onInvalidated)
}));

class FakeSession {
	sessionGeneration = $state(1);
	hasSessionPair = $state(true);
}
const session = new FakeSession();

// Read lazily: the factory runs before this module's body, the getters only during the tests.
vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		get sessionGeneration() {
			return session.sessionGeneration;
		},
		get hasSessionPair() {
			return session.hasSessionPair;
		},
		// `isAfter` comes from organization/live, whose live-state registers for session end on import.
		onSessionEnded: () => () => {}
	}
}));

import { ProjectFilesAccess } from './project-files-access.svelte';

const owner: Writer = { employeeId: 'person-1', owner: true, sessionGeneration: 1 };
const member: Writer = { employeeId: 'person-1', owner: false, sessionGeneration: 1 };
const node = {} as Element;

function makeFrame(writer: Writer | undefined = owner) {
	const project = $state({ id: 'project-1', archived: false, viewer: { files: writer } });
	const organization = $state({ id: 'org-1' });
	const frame = {
		get organizationId() {
			return organization.id;
		},
		projectId: 'project-1',
		project,
		confirmArchiveStatus: vi.fn<(status: { archived: boolean; revision: number }) => boolean>(
			() => true
		),
		reload: vi.fn(async () => {}),
		setToolbarControls: vi.fn()
	};
	return {
		frame,
		project,
		organization,
		context: frame as unknown as ProjectFrameContext<ProjectDetail>
	};
}

function granted(position: Position, writer: Writer | undefined = owner): ProjectFileAccess {
	return { writer, position, archived: false, revision: 4 };
}

const refused = { source: 'api', code: 'not_authorized', message: 'Not a project member.' };
const missing = { source: 'api', code: 'not_found', message: 'No such project.' };
const unreachable = { source: 'network', code: 'unreachable', message: 'Offline.' };

/** Lets every pending read and its follow-up settle. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

function signalOf(call: number): AbortSignal {
	return api.fileAccess.mock.calls[call][2];
}

function invalidate(subscription: number, position?: Position) {
	api.watch.mock.calls[subscription][2](position);
}

beforeEach(() => {
	vi.stubGlobal('document', { activeElement: null });
});

afterEach(() => {
	api.fileAccess.mockReset();
	api.watch.mockReset();
	session.sessionGeneration = 1;
	session.hasSessionPair = true;
	vi.unstubAllGlobals();
});

describe('ProjectFilesAccess watch', () => {
	it('checks access on attach, then watches the organization feed from the confirmed position', async () => {
		const stop = vi.fn();
		api.watch.mockReturnValue(stop);
		api.fileAccess.mockResolvedValue(granted({ epoch: 1, seq: 5 }, member));
		const { context } = makeFrame();
		const access = new ProjectFilesAccess(context);

		access.observer?.(node);
		expect(access.checking).toBe(true);
		expect(api.fileAccess).toHaveBeenCalledWith('org-1', 'project-1', expect.any(AbortSignal));
		await settle();

		expect(access.checking).toBe(false);
		expect(access.unavailable).toBe(false);
		expect(access.projectWriter).toEqual(member);
		expect(api.watch).toHaveBeenCalledExactlyOnceWith(
			'org-1',
			{ epoch: 1, seq: 5 },
			expect.any(Function)
		);
	});

	it('keys the workspace by scope and writer only, so a check in flight never remounts it', async () => {
		api.watch.mockReturnValue(() => {});
		const { context, project, organization } = makeFrame(owner);
		const access = new ProjectFilesAccess(context);
		const firstProject = access.writeScope;
		project.id = 'project-2';
		expect(access.projectWriter).toEqual(owner);
		expect(access.writeScope).not.toBe(firstProject);
		const initial = access.writeScope;

		const pending = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess.mockReturnValueOnce(pending.promise);
		access.observer?.(node);
		expect(access.checking).toBe(true);
		expect(access.writeScope).toBe(initial);
		pending.resolve(granted({ epoch: 1, seq: 5 }, owner));
		await settle();
		expect(access.writeScope).toBe(initial);

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 6 }, member));
		invalidate(0);
		await settle();
		const asMember = access.writeScope;
		expect(asMember).not.toBe(initial);

		api.fileAccess.mockResolvedValueOnce(
			granted({ epoch: 1, seq: 7 }, { ...member, employeeId: 'person-2' })
		);
		invalidate(0);
		await settle();
		const asOtherPerson = access.writeScope;
		expect(asOtherPerson).not.toBe(asMember);

		const sameWriter = { ...member, employeeId: 'person-2', sessionGeneration: 2 };
		project.viewer.files = sameWriter;
		session.sessionGeneration = 2;
		expect(access.projectWriter).toEqual(sameWriter);
		const nextSession = access.writeScope;
		expect(nextSession).not.toBe(asOtherPerson);

		organization.id = 'org-2';
		expect(access.projectWriter).toEqual(sameWriter);
		expect(access.writeScope).not.toBe(nextSession);
	});

	it('does not watch without a session pair', () => {
		session.hasSessionPair = false;
		const access = new ProjectFilesAccess(makeFrame().context);
		expect(access.observer).toBeUndefined();
	});

	it('aborts a superseded read and ignores its late answer, whichever order the answers arrive in', async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }));
		const { context } = makeFrame();
		const access = new ProjectFilesAccess(context);
		access.observer?.(node);
		await settle();

		const superseded = Promise.withResolvers<ProjectFileAccess>();
		const latest = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess.mockReturnValueOnce(superseded.promise).mockReturnValueOnce(latest.promise);
		invalidate(0, { epoch: 1, seq: 6 });
		invalidate(0, { epoch: 1, seq: 7 });

		expect(signalOf(1).aborted).toBe(true);
		expect(signalOf(2).aborted).toBe(false);
		latest.resolve(granted({ epoch: 1, seq: 7 }, member));
		await settle();
		superseded.resolve(granted({ epoch: 1, seq: 6 }, owner));
		await settle();

		expect(access.projectWriter).toEqual(member);
		expect(access.checking).toBe(false);
		expect(api.watch).toHaveBeenCalledOnce();
	});

	it('ignores an answer for a session or project the page has already left', async () => {
		api.watch.mockReturnValue(() => {});
		const pending = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess.mockReturnValueOnce(pending.promise);
		const { context, project, frame } = makeFrame();
		const access = new ProjectFilesAccess(context);
		access.observer?.(node);

		session.sessionGeneration = 2;
		expect(access.checking).toBe(false);
		expect(access.projectWriter).toBeUndefined();
		pending.resolve(granted({ epoch: 1, seq: 5 }, { ...owner, sessionGeneration: 2 }));
		await settle();
		expect(access.projectWriter).toBeUndefined();
		expect(api.watch).not.toHaveBeenCalled();
		expect(frame.confirmArchiveStatus).not.toHaveBeenCalled();

		const next = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess.mockReturnValueOnce(next.promise);
		access.observer?.(node);
		project.id = 'project-2';
		next.resolve(granted({ epoch: 1, seq: 6 }, { ...owner, sessionGeneration: 2 }));
		await settle();
		expect(access.projectWriter).toBeUndefined();
		expect(api.watch).not.toHaveBeenCalled();
		expect(frame.confirmArchiveStatus).not.toHaveBeenCalled();
	});

	it("starts each new scope's watch from that scope, and the old one goes quiet", async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess
			.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, owner))
			.mockResolvedValueOnce(granted({ epoch: 1, seq: 6 }, member));
		const { context, project } = makeFrame(owner);
		const access = new ProjectFilesAccess(context);
		access.observer?.(node);
		await settle();

		project.id = 'project-2';
		invalidate(0);
		access.retry({} as HTMLElement);
		expect(api.fileAccess).toHaveBeenCalledOnce();
		access.observer?.(node);
		expect(api.fileAccess).toHaveBeenLastCalledWith('org-1', 'project-2', expect.any(AbortSignal));
		await settle();
		expect(access.projectWriter).toEqual(member);
		expect(api.watch.mock.calls[1].slice(0, 2)).toEqual(['org-1', { epoch: 1, seq: 6 }]);

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 7 }, owner));
		invalidate(0);
		expect(api.fileAccess).toHaveBeenCalledTimes(2);
		invalidate(1);
		expect(api.fileAccess).toHaveBeenCalledTimes(3);
		expect(api.fileAccess).toHaveBeenLastCalledWith('org-1', 'project-2', expect.any(AbortSignal));
		await settle();
		expect(access.projectWriter).toEqual(owner);
	});

	it('aborts its read, stops watching and goes quiet when torn down', async () => {
		const stop = vi.fn();
		api.watch.mockReturnValue(stop);
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, member));
		const access = new ProjectFilesAccess(makeFrame().context);
		const teardown = access.observer?.(node);
		await settle();

		const pending = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess.mockReturnValueOnce(pending.promise);
		invalidate(0);
		expect(access.checking).toBe(true);
		if (typeof teardown === 'function') teardown();

		expect(signalOf(1).aborted).toBe(true);
		expect(stop).toHaveBeenCalledOnce();
		expect(access.checking).toBe(false);
		pending.resolve(granted({ epoch: 1, seq: 6 }, owner));
		await settle();
		invalidate(0);
		access.retry({} as HTMLElement);

		expect(access.projectWriter).toEqual(member);
		expect(api.fileAccess).toHaveBeenCalledTimes(2);
		expect(api.watch).toHaveBeenCalledOnce();
	});

	it('keeps the newest confirmed position when the feed reports an older one', async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 10 }, owner));
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		access.observer?.(node);
		await settle();

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 8 }, member));
		invalidate(0, { epoch: 1, seq: 7 });
		expect(api.fileAccess).toHaveBeenCalledTimes(2);
		await settle();
		expect(access.projectWriter).toEqual(owner);
	});

	it("compares log positions only within one scope's log", async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 5, seq: 0 }, owner));
		const { context, organization } = makeFrame(owner);
		const access = new ProjectFilesAccess(context);
		access.observer?.(node);
		await settle();

		organization.id = 'org-2';
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 1 }, member));
		access.observer?.(node);
		await settle();
		expect(access.projectWriter).toEqual(member);
		expect(api.watch.mock.calls[1].slice(0, 2)).toEqual(['org-2', { epoch: 1, seq: 1 }]);

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 2 }, owner));
		invalidate(1, { epoch: 1, seq: 3 });
		expect(api.fileAccess).toHaveBeenCalledTimes(3);
		await settle();
		expect(access.projectWriter).toEqual(member);
	});

	it('ignores an authorization older than a position the feed already reported', async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, owner));
		const access = new ProjectFilesAccess(makeFrame().context);
		access.observer?.(node);
		await settle();

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 8 }, member));
		invalidate(0, { epoch: 1, seq: 9 });
		await settle();
		expect(access.projectWriter).toEqual(owner);
		expect(access.unavailable).toBe(false);
		expect(access.checking).toBe(false);

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 2, seq: 0 }, member));
		invalidate(0, { epoch: 1, seq: 9 });
		await settle();
		expect(access.projectWriter).toEqual(member);
	});

	it('keeps the confirmed writer when HQ answers with a contradictory archive status', async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, member));
		const { context, frame } = makeFrame();
		const access = new ProjectFilesAccess(context);
		access.observer?.(node);
		await settle();

		frame.confirmArchiveStatus.mockReturnValueOnce(false);
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 6 }, owner));
		invalidate(0, { epoch: 1, seq: 6 });
		await settle();

		expect(frame.confirmArchiveStatus).toHaveBeenLastCalledWith(
			granted({ epoch: 1, seq: 6 }, owner)
		);
		expect(access.projectWriter).toEqual(member);
		expect(access.unavailable).toBe(false);
	});

	it.each([
		['not_authorized', refused],
		['not_found', missing]
	])('treats a %s refusal as no writer, not an inconclusive check', async (_code, refusal) => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockRejectedValueOnce(refusal);
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		access.observer?.(node);
		await settle();

		expect(access.projectWriter).toBeUndefined();
		expect(access.unavailable).toBe(false);
	});

	it('re-subscribes once from the first confirmed position, and not again after seeding', async () => {
		const stops = [vi.fn(), vi.fn()];
		api.watch.mockReturnValueOnce(stops[0]).mockReturnValueOnce(stops[1]);
		api.fileAccess.mockRejectedValueOnce(refused);
		const access = new ProjectFilesAccess(makeFrame().context);
		access.observer?.(node);
		await settle();

		expect(access.projectWriter).toBeUndefined();
		expect(api.watch).toHaveBeenCalledExactlyOnceWith('org-1', undefined, expect.any(Function));

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 2, seq: 3 }, owner));
		invalidate(0);
		await settle();
		expect(stops[0]).toHaveBeenCalledOnce();
		expect(api.watch).toHaveBeenCalledTimes(2);
		expect(api.watch.mock.calls[1].slice(0, 2)).toEqual(['org-1', { epoch: 2, seq: 3 }]);

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 2, seq: 4 }, member));
		invalidate(1, { epoch: 2, seq: 4 });
		await settle();
		expect(access.projectWriter).toEqual(member);
		expect(api.watch).toHaveBeenCalledTimes(2);
		expect(stops[1]).not.toHaveBeenCalled();
	});

	it('pauses changes after an inconclusive check, and a retry seeds the watch', async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockRejectedValueOnce(unreachable);
		const access = new ProjectFilesAccess(makeFrame().context);
		access.observer?.(node);
		await settle();

		expect(access.unavailable).toBe(true);
		expect(access.checking).toBe(false);
		expect(api.watch).toHaveBeenCalledExactlyOnceWith('org-1', undefined, expect.any(Function));

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 3, seq: 1 }, member));
		access.retry({} as HTMLElement);
		expect(access.checking).toBe(true);
		access.retry({} as HTMLElement);
		expect(api.fileAccess).toHaveBeenCalledTimes(2);
		expect(signalOf(1).aborted).toBe(false);
		await settle();
		expect(access.unavailable).toBe(false);
		expect(access.projectWriter).toEqual(member);
		expect(api.watch.mock.calls[1].slice(0, 2)).toEqual(['org-1', { epoch: 3, seq: 1 }]);
	});

	it('does not focus a workspace that was replaced before the check completed', async () => {
		const button = {} as HTMLElement;
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockRejectedValueOnce(unreachable);
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		const replaced = { focusDraft: vi.fn() };
		const remounted = { focusDraft: vi.fn() };
		access.workspace = replaced;
		access.observer?.(node);
		await settle();

		// The focus check reads the active element when HQ confirms; the remount lands before the read completes.
		vi.stubGlobal('document', {
			get activeElement() {
				queueMicrotask(() => (access.workspace = remounted));
				return button;
			}
		});
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, owner));
		access.retry(button);
		await settle();

		expect(access.workspace).toBe(remounted);
		expect(replaced.focusDraft).not.toHaveBeenCalled();
		expect(remounted.focusDraft).not.toHaveBeenCalled();
	});

	it('hands focus back to the workspace only when a retry reconfirms the same writer', async () => {
		const button = {} as HTMLElement;
		vi.stubGlobal('document', { activeElement: button });
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockRejectedValueOnce(unreachable);
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		const workspace = { focusDraft: vi.fn() };
		access.workspace = workspace;
		access.observer?.(node);
		await settle();

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, owner));
		access.retry(button);
		await settle();
		expect(workspace.focusDraft).toHaveBeenCalledOnce();

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 6 }, member));
		access.retry(button);
		await settle();
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 7 }, member));
		vi.stubGlobal('document', { activeElement: {} });
		access.retry(button);
		await settle();
		expect(workspace.focusDraft).toHaveBeenCalledOnce();
	});

	it('only trusts a writer from this session generation on an unarchived project', async () => {
		api.watch.mockReturnValue(() => {});
		const { context, project } = makeFrame({ ...owner, sessionGeneration: 0 });
		const access = new ProjectFilesAccess(context);
		expect(access.projectWriter).toBeUndefined();

		api.fileAccess.mockResolvedValueOnce(
			granted({ epoch: 1, seq: 5 }, { ...owner, sessionGeneration: 0 })
		);
		access.observer?.(node);
		await settle();
		expect(access.projectWriter).toBeUndefined();

		project.archived = true;
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 6 }, owner));
		invalidate(0);
		await settle();
		expect(access.projectWriter).toBeUndefined();
	});
});

describe('ProjectFilesAccess pre-save check', () => {
	it('returns the writer HQ confirms and remembers it', async () => {
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, member));
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		const signal = new AbortController().signal;

		await expect(access.verifyProjectWriter(signal)).resolves.toEqual(member);
		expect(api.fileAccess).toHaveBeenCalledWith('org-1', 'project-1', signal);
		expect(access.projectWriter).toEqual(member);
	});

	it.each([
		['not_authorized', refused],
		['not_found', missing]
	])("treats HQ's %s refusal as no writer", async (_code, refusal) => {
		api.fileAccess.mockRejectedValueOnce(refusal);
		const access = new ProjectFilesAccess(makeFrame(owner).context);

		await expect(access.verifyProjectWriter(new AbortController().signal)).resolves.toBeUndefined();
		expect(access.projectWriter).toBeUndefined();
		expect(access.unavailable).toBe(false);
	});

	it('rejects an answer that arrives after the session or project changed', async () => {
		const { context, frame, project } = makeFrame(owner);
		const access = new ProjectFilesAccess(context);

		const forOldSession = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess.mockReturnValueOnce(forOldSession.promise);
		const sessionCheck = access.verifyProjectWriter(new AbortController().signal);
		session.sessionGeneration = 2;
		forOldSession.resolve(granted({ epoch: 1, seq: 5 }, owner));
		await expect(sessionCheck).rejects.toThrow('Project file access could not be checked.');
		expect(frame.confirmArchiveStatus).not.toHaveBeenCalled();

		const forOldProject = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess.mockReturnValueOnce(forOldProject.promise);
		const projectCheck = access.verifyProjectWriter(new AbortController().signal);
		project.id = 'project-2';
		forOldProject.resolve(granted({ epoch: 1, seq: 6 }, { ...owner, sessionGeneration: 2 }));
		await expect(projectCheck).rejects.toThrow('Project file access could not be checked.');

		expect(frame.confirmArchiveStatus).not.toHaveBeenCalled();
		expect(access.unavailable).toBe(false);
	});

	it('rejects and pauses changes when access cannot be confirmed', async () => {
		const { context, frame } = makeFrame(owner);
		const access = new ProjectFilesAccess(context);

		frame.confirmArchiveStatus.mockReturnValueOnce(false);
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, member));
		await expect(access.verifyProjectWriter(new AbortController().signal)).rejects.toThrow(
			'Project file access could not be checked.'
		);
		expect(access.unavailable).toBe(true);
		expect(access.projectWriter).toEqual(owner);

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 6 }, owner));
		await expect(access.verifyProjectWriter(new AbortController().signal)).resolves.toEqual(owner);
		expect(access.unavailable).toBe(false);

		api.fileAccess.mockRejectedValueOnce(unreachable);
		await expect(access.verifyProjectWriter(new AbortController().signal)).rejects.toThrow(
			'Project file access could not be checked.'
		);
		expect(access.unavailable).toBe(true);
	});

	it('rejects an answer older than a position the feed already reported', async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, owner));
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		access.observer?.(node);
		await settle();
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 9 }, owner));
		invalidate(0, { epoch: 1, seq: 9 });
		await settle();

		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 8 }, member));
		await expect(access.verifyProjectWriter(new AbortController().signal)).rejects.toThrow(
			'Project file access could not be checked.'
		);
		expect(access.unavailable).toBe(true);
		expect(access.projectWriter).toEqual(owner);
	});

	it('rejects without a second read while a check for this scope is in flight', async () => {
		api.fileAccess.mockReturnValueOnce(Promise.withResolvers<ProjectFileAccess>().promise);
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		access.observer?.(node);

		await expect(access.verifyProjectWriter(new AbortController().signal)).rejects.toThrow(
			'Project file access could not be checked.'
		);
		expect(api.fileAccess).toHaveBeenCalledOnce();
	});

	it('is voided by a watch refresh that starts while it waits', async () => {
		api.watch.mockReturnValue(() => {});
		api.fileAccess.mockResolvedValueOnce(granted({ epoch: 1, seq: 5 }, owner));
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		access.observer?.(node);
		await settle();

		const preflight = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess
			.mockReturnValueOnce(preflight.promise)
			.mockResolvedValueOnce(granted({ epoch: 1, seq: 6 }, member));
		const verified = access.verifyProjectWriter(new AbortController().signal);
		invalidate(0, { epoch: 1, seq: 6 });
		preflight.resolve(granted({ epoch: 1, seq: 6 }, owner));

		await expect(verified).rejects.toThrow('Project file access could not be checked.');
		await settle();
		expect(access.projectWriter).toEqual(member);
	});

	it('rejects with the abort reason when the save is cancelled', async () => {
		const pending = Promise.withResolvers<ProjectFileAccess>();
		api.fileAccess.mockReturnValueOnce(pending.promise);
		const access = new ProjectFilesAccess(makeFrame(owner).context);
		const save = new AbortController();
		const verified = access.verifyProjectWriter(save.signal);

		save.abort(new DOMException('Cancelled', 'AbortError'));
		pending.resolve(granted({ epoch: 1, seq: 5 }, member));

		await expect(verified).rejects.toThrow('Cancelled');
		expect(access.projectWriter).toEqual(owner);
	});

	it('skips the check without a session pair', async () => {
		session.hasSessionPair = false;
		const access = new ProjectFilesAccess(makeFrame(owner).context);

		await expect(access.verifyProjectWriter(new AbortController().signal)).resolves.toBeUndefined();
		expect(api.fileAccess).not.toHaveBeenCalled();
	});
});
