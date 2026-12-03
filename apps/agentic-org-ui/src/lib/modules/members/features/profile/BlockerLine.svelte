<!--
  @component
  What an agent waits on, as text with a real link where it is resolved (TASK-374): never colour alone.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { profileContext } from './context.svelte';
	import { agentBlockerCopy, type AgentBlocker } from '$lib/platform/workspace/agent-blocker';

	let { blocker }: { blocker: AgentBlocker } = $props();

	const ctx = profileContext();
	const line = $derived(
		agentBlockerCopy(
			blocker,
			{ id: ctx.profile.id, officeId: ctx.profile.office?.id },
			(id) => ctx.snapshot.members.find((m) => m.id === id)?.name
		)
	);
	const href = $derived(
		line.inboxRef ? `/inbox?item=${encodeURIComponent(line.inboxRef)}` : '/inbox'
	);
</script>

<p class="text-xs/5 text-fg-secondary" data-testid="agent-blocker">
	{line.text}{#if blocker.kind === 'approval'}
		—
		<a
			href={resolve(href as '/inbox')}
			class="rounded-sm text-link hover:text-brand-text focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
			>Review in Inbox</a
		>{/if}
</p>
