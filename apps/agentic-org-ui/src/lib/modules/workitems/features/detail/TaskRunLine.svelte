<!--
  @component
  The assignee agent's queued run and what it waits on (TASK-371, `TaskRunView`), as a Details row.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { inboxItemHref } from '../../present';
	import { taskRunCopy, type TaskRun } from '../../task-run';

	let { run }: { run: TaskRun } = $props();

	const copy = $derived(taskRunCopy(run));
</script>

<div class="flex items-baseline justify-between gap-3 py-2" data-testid="task-run">
	<dt class="text-xs/5 text-fg-muted">Run</dt>
	<dd class="text-right text-xs/5 text-fg-secondary">
		{copy.text}
		{#if copy.inboxItemId}
			—
			<a href={resolve(inboxItemHref(copy.inboxItemId) as '/')} class="text-link hover:underline">
				Review in Inbox
			</a>
		{/if}
	</dd>
</div>
