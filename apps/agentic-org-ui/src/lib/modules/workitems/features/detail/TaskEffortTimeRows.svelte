<!--
  @component
  Effort, Estimate, and live Total time rows for task detail and the Activity task drawer (T-A324).
  Wired strictly to real backend fields: Effort (`task.effort`), Estimate (real request outcome
  estimate when present), and live Total time (`task.time`, ticking while open). Unsupported or
  unset fields are gracefully omitted rather than inventing values.
-->
<script lang="ts">
	import { liveClock } from '../../live-clock.svelte';
	import { preciseDuration } from '../../present';
	import {
		formatCompactDuration,
		formatTaskEffort,
		formatTaskEstimate,
		liveTaskTotalSeconds
	} from '../../task-metrics';
	import type { TaskDetail } from '../../types';

	let {
		task,
		variant = 'side'
	}: {
		task: Pick<TaskDetail, 'ref' | 'effort' | 'request' | 'time'>;
		variant?: 'side' | 'panel';
	} = $props();

	const effortText = $derived(formatTaskEffort(task.effort));
	const estimateText = $derived(formatTaskEstimate(task.request?.outcome));
	const totalSeconds = $derived(
		liveTaskTotalSeconds(task.time, task.time.open ? liveClock.nowMs : 0)
	);
	const totalText = $derived(totalSeconds !== null ? formatCompactDuration(totalSeconds) : null);
	const totalTitle = $derived.by(() => {
		if (totalSeconds === null) return undefined;
		const precise = preciseDuration(totalSeconds);
		return precise ? `${precise}${task.time.open ? ' so far' : ''}` : undefined;
	});
</script>

{#if variant === 'side'}
	{#if effortText}
		<div class="flex items-baseline justify-between gap-3 py-2" data-testid="work-effort">
			<dt class="text-xs/5 text-fg-muted">Effort</dt>
			<dd class="text-fg-secondary tabular-nums">{effortText}</dd>
		</div>
	{/if}
	{#if estimateText}
		<div class="flex items-baseline justify-between gap-3 py-2" data-testid="work-estimate">
			<dt class="text-xs/5 text-fg-muted">Estimate</dt>
			<dd class="text-right text-fg-secondary tabular-nums [overflow-wrap:anywhere]">
				{estimateText}
			</dd>
		</div>
	{/if}
	{#if totalText}
		<div class="flex items-baseline justify-between gap-3 py-2" data-testid="work-total-time">
			<dt class="text-xs/5 text-fg-muted">Total time</dt>
			<dd class="text-fg-secondary tabular-nums" data-work-total-time={task.ref} title={totalTitle}>
				{totalText}
			</dd>
		</div>
	{/if}
{:else}
	{#if effortText}
		<dt class="text-fg-muted">Effort</dt>
		<dd class="text-fg tabular-nums" data-testid="panel-effort">{effortText}</dd>
	{/if}
	{#if estimateText}
		<dt class="text-fg-muted">Estimate</dt>
		<dd class="text-fg tabular-nums [overflow-wrap:anywhere]" data-testid="panel-estimate">
			{estimateText}
		</dd>
	{/if}
	{#if totalText}
		<dt class="text-fg-muted">Total time</dt>
		<dd
			class="text-fg tabular-nums"
			data-testid="panel-total-time"
			data-work-total-time={task.ref}
			title={totalTitle}
		>
			{totalText}
		</dd>
	{/if}
{/if}
