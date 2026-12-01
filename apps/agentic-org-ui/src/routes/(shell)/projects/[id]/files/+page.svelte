<script lang="ts">
	import FilesWorkspace from '$lib/modules/files/features/workspace/FilesWorkspace.svelte';
	import { isAfter } from '$lib/modules/organization/live';
	import { projectsApi, watchProjectFilesAccess } from '$lib/modules/projects/api';
	import type { ProjectDetail, ProjectFileAccess } from '$lib/modules/projects/types';
	import { Button } from '$lib/components/ui/button';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { projectFrame } from '$lib/platform/workspace/project-frame';
	import { toAppError, type Position } from '$lib/proto';

	type Writer = ProjectDetail['viewer']['files'];
	const frame = projectFrame<ProjectDetail>();
	const projectId = $derived(frame.project.id);
	const scope = $derived(
		JSON.stringify([frame.organizationId, projectId, appSession.sessionGeneration])
	);
	const frameWriter = $derived(frame.project.viewer.files);
	let access = $state.raw<{ scope: string; writer: Writer }>();
	let checking = $state<string>();
	let unavailable = $state<string>();
	let workspace = $state<ReturnType<typeof FilesWorkspace>>();
	let retryAccess = $state<(from: HTMLElement) => void>();
	const accessUnavailable = $derived(unavailable === scope);
	let revision = 0;
	let latestAuthorization: { scope: string; position: Position } | undefined;

	function noteAuthorization(requestedScope: string, position: Position) {
		if (
			latestAuthorization?.scope !== requestedScope ||
			isAfter(position, latestAuthorization.position)
		) {
			latestAuthorization = { scope: requestedScope, position };
		}
	}
	const projectWriter = $derived(
		access?.scope === scope
			? access.writer
			: frameWriter?.sessionGeneration === appSession.sessionGeneration
				? frameWriter
				: undefined
	);
	const writeScope = $derived(
		JSON.stringify([scope, projectWriter?.employeeId, projectWriter?.owner])
	);

	async function readAccess(
		requestedScope: string,
		organizationId: string,
		projectId: string,
		signal: AbortSignal,
		purpose: 'watch' | 'preflight',
		onConfirmed?: (writer: Writer) => void
	): Promise<{ writer: Writer; position?: ProjectFileAccess['position'] } | undefined> {
		const requestRevision = revision;
		let result: ProjectFileAccess | undefined;
		let inconclusive = false;
		try {
			result = await projectsApi.fileAccess(organizationId, projectId, signal);
		} catch (err) {
			const failure = toAppError(err);
			inconclusive =
				failure.source !== 'api' ||
				(failure.code !== 'not_authorized' && failure.code !== 'not_found');
		}
		if (signal.aborted || requestRevision !== revision || requestedScope !== scope) return;
		if (inconclusive) {
			unavailable = requestedScope;
			return;
		}
		if (result) {
			const olderAuthorization =
				latestAuthorization?.scope === requestedScope &&
				isAfter(latestAuthorization.position, result.position);
			if (olderAuthorization || !frame.confirmArchiveStatus(result)) {
				if (purpose === 'preflight') unavailable = requestedScope;
				return;
			}
			noteAuthorization(requestedScope, result.position);
		}
		const writer =
			!frame.project.archived && result?.writer?.sessionGeneration === appSession.sessionGeneration
				? result.writer
				: undefined;
		onConfirmed?.(writer);
		unavailable = undefined;
		access = { scope: requestedScope, writer };
		return { writer, position: result?.position };
	}

	async function verifyProjectWriter(signal: AbortSignal) {
		if (!appSession.hasSessionPair) return;
		const result =
			checking === scope
				? undefined
				: await readAccess(scope, frame.organizationId, projectId, signal, 'preflight');
		signal.throwIfAborted();
		if (!result) throw new Error('Project file access could not be checked.');
		return result.writer;
	}

	function observeAccess(requestedScope: string, organizationId: string, projectId: string) {
		return () => {
			let pending: AbortController | undefined;
			let stop: (() => void) | undefined;
			let seeded = false;
			let disposed = false;
			function refresh(from?: HTMLElement, position?: Position) {
				if (disposed || requestedScope !== scope) return;
				if (position) noteAuthorization(requestedScope, position);
				pending?.abort();
				const request = new AbortController();
				pending = request;
				revision += 1;
				checking = requestedScope;
				let focusWorkspace: typeof workspace;
				void readAccess(
					requestedScope,
					organizationId,
					projectId,
					request.signal,
					'watch',
					(writer) => {
						if (
							from &&
							document.activeElement === from &&
							writer &&
							writer.employeeId === projectWriter?.employeeId &&
							writer.owner === projectWriter?.owner
						) {
							focusWorkspace = workspace;
						}
					}
				).then((result) => {
					if (pending !== request || request.signal.aborted || requestedScope !== scope) return;
					pending = undefined;
					checking = undefined;
					if (!stop || (!seeded && result?.position)) {
						stop?.();
						seeded = !!result?.position;
						stop = watchProjectFilesAccess(organizationId, result?.position, (position) =>
							refresh(undefined, position)
						);
					}
					if (focusWorkspace === workspace) void focusWorkspace?.focusDraft();
				});
			}
			retryAccess = refresh;
			refresh();
			return () => {
				disposed = true;
				stop?.();
				pending?.abort();
				if (retryAccess === refresh) retryAccess = undefined;
				if (checking === requestedScope) checking = undefined;
			};
		};
	}
</script>

<section
	aria-label="Project files"
	class="flex flex-col gap-4 px-4 py-6 sm:px-6 lg:px-8"
	{@attach appSession.hasSessionPair
		? observeAccess(scope, frame.organizationId, projectId)
		: undefined}
>
	<h2 class="text-base/7 font-semibold text-fg">Project Files</h2>
	{#if accessUnavailable}
		<div class="flex flex-wrap items-center gap-3">
			<p role="alert" class="text-sm/6 text-fg-body">
				File changes are paused until access can be checked.
			</p>
			<Button
				type="button"
				size="sm"
				variant="outline"
				onclick={(event) => {
					if (checking !== scope) retryAccess?.(event.currentTarget);
				}}
				aria-disabled={checking === scope}
			>
				{checking === scope ? 'Checking access…' : 'Retry access check'}
			</Button>
		</div>
	{/if}
	{#key writeScope}
		<FilesWorkspace
			bind:this={workspace}
			organizationId={frame.organizationId}
			{projectId}
			readOnly={!!frame.project.stale || frame.project.archived}
			{projectWriter}
			checkingAccess={checking === scope || accessUnavailable}
			recheckProjectWriter={verifyProjectWriter}
		/>
	{/key}
</section>
