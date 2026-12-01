<script lang="ts">
	import FilesWorkspace from '$lib/modules/files/features/workspace/FilesWorkspace.svelte';
	import { projectsApi, watchProjectFilesAccess } from '$lib/modules/projects/api';
	import type { ProjectDetail, ProjectFileAccess } from '$lib/modules/projects/types';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { projectFrame } from '$lib/platform/workspace/project-frame';

	type Writer = ProjectDetail['viewer']['files'];
	const frame = projectFrame<ProjectDetail>();
	const scope = $derived(
		JSON.stringify([frame.organizationId, frame.project.id, appSession.sessionGeneration])
	);
	const frameWriter = $derived(frame.project.viewer.files);
	let access = $state.raw<{ scope: string; writer: Writer }>();
	let checking = $state<string>();
	let revision = 0;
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
		signal: AbortSignal
	): Promise<ProjectFileAccess | undefined> {
		const requestRevision = revision;
		const result = await projectsApi
			.fileAccess(organizationId, projectId, signal)
			.catch(() => undefined);
		if (signal.aborted || requestRevision !== revision || requestedScope !== scope) return;
		const writer =
			result?.writer?.sessionGeneration === appSession.sessionGeneration
				? result.writer
				: undefined;
		access = { scope: requestedScope, writer };
		return result && { ...result, writer };
	}

	async function verifyProjectWriter(signal: AbortSignal) {
		if (checking === scope || !appSession.hasSessionPair) return;
		return (await readAccess(scope, frame.organizationId, frame.project.id, signal))?.writer;
	}

	function observeAccess(requestedScope: string, organizationId: string, projectId: string) {
		return () => {
			let pending: AbortController | undefined;
			let stop: (() => void) | undefined;
			let seeded = false;
			let disposed = false;
			function refresh() {
				if (disposed || requestedScope !== scope) return;
				pending?.abort();
				const request = new AbortController();
				pending = request;
				revision += 1;
				checking = requestedScope;
				void readAccess(requestedScope, organizationId, projectId, request.signal).then(
					(result) => {
						if (pending !== request || request.signal.aborted || requestedScope !== scope) return;
						pending = undefined;
						checking = undefined;
						if (!stop || (!seeded && result)) {
							stop?.();
							seeded = !!result;
							stop = watchProjectFilesAccess(organizationId, result?.position, refresh);
						}
					}
				);
			}
			refresh();
			return () => {
				disposed = true;
				stop?.();
				pending?.abort();
				if (checking === requestedScope) checking = undefined;
			};
		};
	}
</script>

<section
	aria-label="Project files"
	class="flex flex-col gap-4 px-4 py-6 sm:px-6 lg:px-8"
	{@attach appSession.hasSessionPair
		? observeAccess(scope, frame.organizationId, frame.project.id)
		: undefined}
>
	<h2 class="text-base/7 font-semibold text-fg">Project Files</h2>
	{#key writeScope}
		<FilesWorkspace
			organizationId={frame.organizationId}
			projectId={frame.project.id}
			readOnly={frame.project.archived || !!frame.project.stale}
			{projectWriter}
			checkingAccess={checking === scope}
			recheckProjectWriter={verifyProjectWriter}
		/>
	{/key}
</section>
