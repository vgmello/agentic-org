<!--
  @component
  The assignee agent's queued run and what it waits on (TASK-371, `TaskRunView`), as a Details row.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { inboxItemHref } from '../../present';
	import type { TaskRun } from '../../task-run';

	let { run }: { run: TaskRun } = $props();
</script>

<div class="flex items-baseline justify-between gap-3 py-2" data-testid="task-run">
	<dt class="text-xs/5 text-fg-muted">Run</dt>
	<dd class="text-right text-xs/5 text-fg-secondary">
		{run.text}
		{#if run.inboxRef}
			—
			<a
				href={resolve(inboxItemHref(run.inboxRef) as '/')}
				class="rounded-sm text-link hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
			>
				Review in Inbox
			</a>
		{/if}
	</dd>
</div>
