<!--
  @component
  The Activity item panel (T-A324 slice A3): the task named by `?item=` beside the stream, without leaving
  Activity. Loaded lazily by `ActivityItemPanelHost`. A modal Sheet: Escape and the close button close it, focus
  moves in on open and back to the opener on close. An unreadable task reads as "not available" so a member
  never learns whether it exists.
-->
<script lang="ts">
	import { onDestroy } from 'svelte';
	import { afterNavigate, goto } from '$app/navigation';
	import { base, resolve } from '$app/paths';
	import { page } from '$app/state';
	import EmptyState from '$lib/components/EmptyState.svelte';
	import ErrorState from '$lib/components/ErrorState.svelte';
	import * as Sheet from '$lib/components/ui/sheet';
	import {
		PRIORITY_WORD,
		TYPE_WORD,
		projectHref,
		severityWord,
		stripDraftIdeationMarker,
		taskHref,
		teamHref
	} from '$lib/modules/workitems';
	import { StatusBadge, TaskEffortTimeRows, WorkIcon } from '$lib/modules/workitems/ui';
	import { focusDestinationHeading } from '$lib/platform/workspace/focus-destination';
	import { ItemPanelController } from './item-panel.svelte';
	import type { ItemPanelOpening } from './item-panel-opening';

	let { organizationId, opening }: { organizationId: string; opening: ItemPanelOpening } = $props();

	const controller = new ItemPanelController({ organizationId: () => organizationId });
	onDestroy(() => controller.dispose());
	const key = $derived(page.url.searchParams.get('item'));
	controller.open(page.url.searchParams.get('item'));

	// Mounted after the opening navigation, so this sees the later ones. Back resets focus to the body after the
	// Sheet returns it, so focus goes back to the opener, or to the page heading when the panel opened on load.
	afterNavigate(({ to }) => {
		const next = to?.url.searchParams.get('item') ?? null;
		controller.open(next);
		if (next !== null) return;
		if (opening.opener?.isConnected) opening.opener.focus();
		else void focusDestinationHeading();
		opening.opener = null;
		opening.pushed = false;
	});

	function close() {
		if (opening.pushed) {
			opening.pushed = false;
			history.back();
			return;
		}
		const url = new URL(page.url);
		url.searchParams.delete('item');
		void goto(resolve(`${url.pathname.slice(base.length)}${url.search}` as '/activity'), {
			replaceState: true,
			keepFocus: true,
			noScroll: true
		});
	}

	function onretry() {
		controller.open(null);
		controller.open(key);
	}

	let content = $state<HTMLElement | null>(null);
	const panel = $derived(controller.state);
	const title = $derived(
		panel.phase === 'ready'
			? panel.task.title
			: panel.phase === 'not_found'
				? "This task isn't available"
				: 'Task'
	);
</script>

<Sheet.Root
	open={key !== null}
	onOpenChange={(next) => {
		if (!next) close();
	}}
>
	<Sheet.Content
		side="right"
		bind:ref={content}
		onOpenAutoFocus={(event) => {
			// Focus the panel itself: the close button's tooltip would take the first Escape.
			event.preventDefault();
			content?.focus();
		}}
		data-testid="activity-item-panel"
		class="gap-0 overflow-y-auto p-0 motion-reduce:animate-none motion-reduce:transition-none data-[side=right]:w-full data-[side=right]:sm:max-w-md"
	>
		<Sheet.Header class="gap-2 border-b border-line-subtle p-4 pe-14">
			{#if panel.phase === 'ready'}
				{@const t = panel.task}
				<div class="flex flex-wrap items-center gap-2 text-xs/5 text-fg-muted">
					<span class="inline-flex items-center gap-1 font-medium text-fg-secondary">
						<WorkIcon name={t.type} class="size-4 text-fg-muted" />
						<span>{TYPE_WORD[t.type]}</span>
						<span class="font-mono">{t.ref}</span>
					</span>
					<StatusBadge status={t.status} needsMe={t.needsMe} />
				</div>
			{/if}
			<Sheet.Title class="text-base/6 font-semibold text-fg [overflow-wrap:anywhere]">
				{title}
			</Sheet.Title>
			<Sheet.Description class="sr-only">Task summary from Activity</Sheet.Description>
		</Sheet.Header>

		{#if panel.phase === 'loading' || panel.phase === 'idle'}
			<p class="p-4 text-sm/6 text-fg-muted" aria-live="polite">Loading…</p>
		{:else if panel.phase === 'not_found'}
			<EmptyState
				level={3}
				title="Nothing to show"
				description="It may have been removed, or you may not have access."
			/>
		{:else if panel.phase === 'error'}
			<ErrorState level={3} title="Couldn't load this task" message={panel.message} {onretry} />
		{:else}
			{@const t = panel.task}
			{@const description = stripDraftIdeationMarker(t.description)}
			<section aria-labelledby="activity-item-details" class="border-b border-line-subtle p-4">
				<h3
					id="activity-item-details"
					class="mb-2.5 text-xs/5 font-semibold tracking-wide text-fg-muted uppercase"
				>
					Work details
				</h3>
				<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 text-sm/6">
					<dt class="text-fg-muted">Assignee</dt>
					<dd class="text-fg [overflow-wrap:anywhere]">
						{t.assignee?.name ?? t.assignedTeam?.name ?? 'Unassigned'}
					</dd>
					<dt class="text-fg-muted">Priority</dt>
					<dd class="text-fg">{PRIORITY_WORD[t.priority]}</dd>
					{#if t.type === 'bug'}
						<dt class="text-fg-muted">Severity</dt>
						<dd class={t.severity === 'critical' ? 'text-danger-text' : 'text-fg'}>
							{severityWord(t.severity)}
						</dd>
					{/if}
					{#if t.project}
						<dt class="text-fg-muted">Project</dt>
						<dd class="[overflow-wrap:anywhere]">
							<a
								href={resolve(projectHref(t.project.id) as '/')}
								class="font-medium text-link hover:underline"
							>
								{t.project.name}
							</a>
						</dd>
					{/if}
					<dt class="text-fg-muted">Team</dt>
					<dd class="[overflow-wrap:anywhere]">
						<a
							href={resolve(teamHref(t.team.id) as '/')}
							class="font-medium text-link hover:underline"
						>
							{t.team.name}
						</a>
					</dd>
					<TaskEffortTimeRows task={t} variant="panel" />
					{#if t.run}
						<dt class="text-fg-muted">Run</dt>
						<dd class="text-fg-secondary [overflow-wrap:anywhere]">{t.run.text}</dd>
					{/if}
				</dl>
			</section>
			{#if t.steps.length > 0}
				<section
					aria-labelledby="activity-item-checklist"
					class="flex flex-col gap-2 border-b border-line-subtle p-4"
				>
					<div class="flex items-baseline justify-between gap-2">
						<h3
							id="activity-item-checklist"
							class="text-xs/5 font-semibold tracking-wide text-fg-muted uppercase"
						>
							Checklist
						</h3>
						<span class="text-xs/5 text-fg-muted tabular-nums">
							{t.checklist.done}/{t.checklist.total}
						</span>
					</div>
					<ul role="list" class="flex flex-col gap-1.5 text-sm/6">
						{#each t.steps as step (step.id)}
							<li class="flex items-start gap-2">
								<span
									class={[
										'mt-1.5 inline-block size-2 shrink-0 rounded-full',
										step.done ? 'bg-positive-emphasis' : 'bg-line-strong'
									]}
									aria-hidden="true"
								></span>
								<span
									class={[
										'[overflow-wrap:anywhere]',
										step.done ? 'text-fg-muted line-through' : 'text-fg-body'
									]}
								>
									<span class="sr-only">{step.done ? 'Completed: ' : 'Pending: '}</span>{step.text}
								</span>
							</li>
						{/each}
					</ul>
				</section>
			{/if}
			<section aria-labelledby="activity-item-desc" class="flex flex-col gap-2 p-4">
				<h3 id="activity-item-desc" class="text-sm/6 font-semibold text-fg">Description</h3>
				{#if description}
					<p class="whitespace-pre-wrap text-sm/6 text-fg-body [overflow-wrap:anywhere]">
						{description}
					</p>
				{:else}
					<p class="text-sm/6 text-fg-muted">No description yet.</p>
				{/if}
			</section>
			<div class="mt-auto border-t border-line-subtle p-4">
				<a
					href={resolve(taskHref(t.ref) as '/work')}
					class="inline-flex min-h-11 items-center font-medium text-link hover:underline"
				>
					Open full page
				</a>
			</div>
		{/if}
	</Sheet.Content>
</Sheet.Root>
