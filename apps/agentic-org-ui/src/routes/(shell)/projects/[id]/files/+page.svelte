<script lang="ts">
	import FilesWorkspace from '$lib/modules/files/features/workspace/FilesWorkspace.svelte';
	import { ProjectFilesAccess } from '$lib/modules/projects/features/files/project-files-access.svelte';
	import type { ProjectDetail } from '$lib/modules/projects/types';
	import { Button } from '$lib/components/ui/button';
	import { projectFrame } from '$lib/platform/workspace/project-frame';

	const frame = projectFrame<ProjectDetail>();
	const access = new ProjectFilesAccess(frame);
</script>

<section
	aria-label="Project files"
	class="flex flex-col gap-4 px-4 py-6 sm:px-6 lg:px-8"
	{@attach access.observer}
>
	<h2 class="text-base/7 font-semibold text-fg">Project Files</h2>
	{#if access.unavailable}
		<div class="flex flex-wrap items-center gap-3">
			<p role="alert" class="text-sm/6 text-fg-body">
				File changes are paused until access can be checked.
			</p>
			<Button
				type="button"
				size="sm"
				variant="outline"
				onclick={(event) => access.retry(event.currentTarget)}
				aria-disabled={access.checking}
			>
				{access.checking ? 'Checking access…' : 'Retry access check'}
			</Button>
		</div>
	{/if}
	{#key access.writeScope}
		<FilesWorkspace
			bind:this={access.workspace}
			organizationId={frame.organizationId}
			projectId={access.projectId}
			readOnly={!!frame.project.stale || frame.project.archived}
			projectWriter={access.projectWriter}
			checkingAccess={access.checking || access.unavailable}
			recheckProjectWriter={access.verifyProjectWriter}
		/>
	{/key}
</section>
