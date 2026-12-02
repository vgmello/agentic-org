<script lang="ts">
	import { activityKindLabel, when } from '../../present';
	import type { TaskDetail } from '../../types';

	let { activity, headingId }: { activity: TaskDetail['activity']; headingId: string } = $props();
</script>

<!-- Immutable Activity feed (newest last; unknown event kinds render as "Unknown change") -->
<section
	aria-labelledby={headingId}
	class="flex flex-col gap-3 rounded-xl bg-surface-raised p-4 outline-1 -outline-offset-1 outline-line"
	data-testid="activity-section"
>
	<h3 id={headingId} class="text-sm/6 font-semibold text-fg">Activity</h3>
	{#if activity.length === 0}
		<p class="text-sm/6 text-fg-muted">No activity recorded.</p>
	{:else}
		<ol class="flex flex-col gap-2.5 text-sm/6" data-testid="activity-events">
			{#each activity as ev (ev.id)}
				{@const known = activityKindLabel(ev.kind) !== 'unknown'}
				<li class="flex flex-col gap-0.5 border-l-2 border-line pl-3">
					<div class="flex flex-wrap items-baseline justify-between gap-2">
						<p class="text-fg-secondary [overflow-wrap:anywhere]">
							{#if known}
								<span class="font-medium text-fg">{ev.actor ? ev.actor.name : 'System'}</span>
								{ev.text}
							{:else}
								<span class="font-medium text-fg">Unknown change</span>
								{#if ev.actor}
									by {ev.actor.name}
								{/if}
							{/if}
						</p>
						<time class="shrink-0 text-xs/5 text-fg-muted" datetime={ev.at}>{when(ev.at)}</time>
					</div>
					{#if known && ev.note}
						<p class="text-xs/5 text-fg-muted [overflow-wrap:anywhere]">{ev.note}</p>
					{/if}
				</li>
			{/each}
		</ol>
	{/if}
</section>
