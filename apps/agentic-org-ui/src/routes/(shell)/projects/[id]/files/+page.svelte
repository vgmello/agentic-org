<script lang="ts">
	import FilesWorkspace from '$lib/modules/files/features/workspace/FilesWorkspace.svelte';
	import type { ProjectDetail } from '$lib/modules/projects/types';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { projectFrame } from '$lib/platform/workspace/project-frame';

	const frame = projectFrame<ProjectDetail>();
	const writer = $derived(frame.project.viewer.files);
	const projectWriter = $derived(
		writer?.sessionGeneration === appSession.sessionGeneration ? writer : undefined
	);
</script>

<section aria-label="Project files" class="flex flex-col gap-4 px-4 py-6 sm:px-6 lg:px-8">
	<h2 class="text-base/7 font-semibold text-fg">Project Files</h2>
	{#key appSession.sessionGeneration}
		<FilesWorkspace
			organizationId={frame.organizationId}
			projectId={frame.project.id}
			readOnly={frame.project.archived || !!frame.project.stale}
			{projectWriter}
		/>
	{/key}
</section>
