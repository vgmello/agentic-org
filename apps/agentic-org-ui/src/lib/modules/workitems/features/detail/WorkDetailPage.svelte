<!--
  @component
  Full page for any Task, Bug or Request at `/work/[ref]` (work-items-ux §7, §9; feature-requests-ux §3;
  costs-and-insights-ux §2, §4). Uses Resource + Loaded (explicitly handling loading, unavailable, unsupported,
  error, not_found, stale, and ready).
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { onDestroy } from 'svelte';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { toast } from 'svelte-sonner';
	import Loaded from '$lib/components/Loaded.svelte';
	import { Resource } from '$lib/components/resource.svelte';
	import { pageTitle } from '$lib/nav';
	import { maybeShellData } from '$lib/platform/workspace/shell-data-context';
	import { toAppError } from '$lib/proto';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { Label } from '$lib/components/ui/label';
	import {
		errorClass,
		gutters,
		inputClass,
		mobileButton,
		selectClass,
		textareaClass
	} from '$lib/components/classes';
	import { workItemsApi } from '../../api';
	import {
		isDraftIdeationTask,
		stripDraftIdeationMarker,
		withDraftIdeationMarker
	} from '../../ideation';
	import {
		STATUS_WORD,
		TYPE_WORD,
		WORK_URL,
		inboxItemHref,
		isOpen,
		normalizeRef,
		titleError
	} from '../../present';
	import type { CloseAs, TaskDetail, TaskStatus } from '../../types';
	import { runCarriesNeedsMe } from '../../task-run';
	import WorkIcon from '../../components/WorkIcon.svelte';
	import StatusBadge from '../../components/StatusBadge.svelte';
	import BudgetChip from '../../components/BudgetChip.svelte';
	import StaleBanner from '../../components/StaleBanner.svelte';
	import CaptureDialog from '../capture/CaptureDialog.svelte';
	import ChecklistSection from './ChecklistSection.svelte';
	import DiscussionSection from './DiscussionSection.svelte';
	import type { WorkCommentOrigin } from './work-comment-submission.svelte';
	import BugSection from './BugSection.svelte';
	import RequestSection from './RequestSection.svelte';
	import WorkSideColumn from './WorkSideColumn.svelte';
	import WorkDetailActivity from './WorkDetailActivity.svelte';
	import WorkDetailDialogs from './WorkDetailDialogs.svelte';
	import WorkDetailOutputAndWhy from './WorkDetailOutputAndWhy.svelte';

	let {
		organizationId,
		refParam,
		embedded = false,
		onchanged
	}: {
		organizationId: string;
		refParam: string;
		embedded?: boolean;
		onchanged?: () => void;
	} = $props();

	const shellData = maybeShellData();
	async function reloadDetail() {
		await taskRead.reload();
		void shellData?.refresh();
		onchanged?.();
	}
	const uid = $props.id();
	type LookupResult = { found: true; task: TaskDetail } | { found: false; message: string };
	async function fetchTask(): Promise<LookupResult> {
		try {
			const task = await workItemsApi.task(organizationId, normalizeRef(refParam));
			return { found: true, task };
		} catch (e) {
			const err = toAppError(e);
			if (err.source === 'api' && err.code === 'not_found') {
				return { found: false, message: err.message };
			}
			throw e;
		}
	}

	const taskRead = new Resource<LookupResult>(() => fetchTask());
	const choicesRead = new Resource((signal) => workItemsApi.choices(organizationId, signal));
	const choices = $derived(choicesRead.data ?? null);
	// Edit title/description state
	let editing = $state(false);
	let editTitle = $state('');
	let editDesc = $state('');
	let editBusy = $state(false);
	let editError = $state<string | undefined>();

	// Action modals
	let statusBusy = $state(false);
	let publishBusy = $state(false);
	let closeOpen = $state(false);
	let closeKind = $state<CloseAs['as']>('done');
	let reopenOpen = $state(false);
	let blockOpen = $state(false);
	let createFixOpen = $state(false);

	const task = $derived(taskRead.data?.found ? taskRead.data.task : undefined);
	const commentScope = $derived(
		JSON.stringify([appSession.sessionGeneration, organizationId, normalizeRef(refParam)])
	);
	let mounted = true;
	onDestroy(() => (mounted = false));

	// A temporary loading or error view still belongs to the same comment scope.
	const isCurrentComment = ({ scope, taskId }: WorkCommentOrigin) =>
		mounted && scope === commentScope && (!task || task.id === taskId);

	function refreshDiscussion(origin?: WorkCommentOrigin) {
		if (origin ? isCurrentComment(origin) : mounted) void reloadDetail();
	}

	const documentTitle = $derived.by(() => {
		if (taskRead.state !== 'ready') return pageTitle('Work');
		if (!task) return pageTitle('Task not found', 'Work');
		return pageTitle(`${task.ref} ${task.title}`, 'Work');
	});

	function startEdit(t: TaskDetail) {
		editTitle = t.title;
		editDesc = isDraftIdeationTask(t) ? stripDraftIdeationMarker(t.description) : t.description;
		editError = undefined;
		editing = true;
	}

	async function saveEdit(event: SubmitEvent, t: TaskDetail) {
		event.preventDefault();
		if (editBusy || t.stale) return;
		const err = titleError(editTitle);
		if (err) {
			editError = err;
			return;
		}
		editBusy = true;
		editError = undefined;
		try {
			const nextDesc = isDraftIdeationTask(t) ? withDraftIdeationMarker(editDesc) : editDesc.trim();
			await workItemsApi.edit(organizationId, t.id, {
				title: editTitle.trim(),
				description: nextDesc,
				expectedRevision: t.revision
			});
			editing = false;
			toast.success(`Updated ${t.ref}.`);
			await reloadDetail();
		} catch (e) {
			editError = toAppError(e).message;
		} finally {
			editBusy = false;
		}
	}

	/** Deterministic Publish to To do (TASK-142): strips Draft marker with zero AI rewrite. */
	async function publishDraftTask(t: TaskDetail) {
		if (publishBusy || t.stale || !t.can.edit) return;
		publishBusy = true;
		try {
			await workItemsApi.edit(organizationId, t.id, {
				title: t.title,
				description: stripDraftIdeationMarker(t.description),
				expectedRevision: t.revision
			});
			toast.success(`Published ${t.ref} to To do — ideation comments archived.`);
			await reloadDetail();
		} catch (e) {
			toast.error(toAppError(e).message);
		} finally {
			publishBusy = false;
		}
	}

	async function changeStatus(t: TaskDetail, selectEl: HTMLSelectElement) {
		const next = selectEl.value as TaskStatus;
		if (statusBusy || t.stale || next === t.status) return;
		if (next === 'blocked') {
			selectEl.value = t.status;
			blockOpen = true;
			return;
		}
		if (next === 'done' || next === 'cancelled') {
			selectEl.value = t.status;
			closeKind = next;
			closeOpen = true;
			return;
		}
		statusBusy = true;
		try {
			await workItemsApi.setStatus(organizationId, t.id, {
				status: next,
				expectedRevision: t.revision
			});
			toast.success(`Moved ${t.ref} to ${STATUS_WORD[next]}.`);
			await reloadDetail();
		} catch (e) {
			selectEl.value = t.status;
			toast.error(toAppError(e).message);
		} finally {
			statusBusy = false;
		}
	}
</script>

<svelte:head>
	{#if !embedded}
		<title>{documentTitle}</title>
	{/if}
</svelte:head>

{#if !embedded}
	<div class="{gutters} pt-6">
		<a
			href={resolve(WORK_URL)}
			class="inline-flex min-h-6 items-center rounded-sm text-sm/6 font-semibold text-link hover:text-brand-text focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus max-[639px]:min-h-11"
		>
			Work
		</a>
	</div>
{/if}

<Loaded
	resource={taskRead}
	label="the work item"
	error="Couldn't load this work item"
	place="Work item"
	area="Work"
>
	{#snippet children(lookup)}
		{#if !lookup.found}
			<header class="border-b border-line-subtle {gutters} pt-2 pb-6">
				<h2
					id="work-detail-heading"
					tabindex="-1"
					class="text-base/7 focus:outline-none font-semibold text-fg [overflow-wrap:anywhere]"
				>
					Task not found
				</h2>
				<p class="mt-1 max-w-2xl text-sm/6 text-fg-muted">{lookup.message}</p>
			</header>
		{:else}
			{@const t = lookup.task}
			{@const isStale = !!t.stale}
			{@const draftIdeation = isDraftIdeationTask(t)}
			{@const displayDescription = draftIdeation
				? stripDraftIdeationMarker(t.description)
				: t.description}

			{#if t.stale}
				<StaleBanner stale={t.stale} retrying={taskRead.reloading} onretry={() => reloadDetail()} />
			{/if}

			<!-- Header -->
			<header
				class="border-b border-line-subtle {gutters} pt-2 pb-6"
				data-testid="work-detail-header"
			>
				<div class="flex flex-wrap items-start justify-between gap-4">
					<div class="flex min-w-0 flex-1 flex-col gap-2">
						<div class="flex flex-wrap items-center gap-2 text-xs/5 text-fg-muted">
							<span class="inline-flex items-center gap-1 font-medium text-fg-secondary">
								<WorkIcon name={t.type} class="size-4 text-fg-muted" />
								<span>{TYPE_WORD[t.type]}</span>
								<span class="font-mono">{t.ref}</span>
							</span>
							<StatusBadge status={t.status} needsMe={t.needsMe} />
							{#if t.budget}
								<BudgetChip budget={t.budget} hold={t.budgetHold} />
							{/if}
							{#if t.reopenCount > 0}
								<span
									class="inline-flex items-center gap-1 text-fg-muted tabular-nums"
									data-testid="reopen-count"
								>
									<WorkIcon name="rotate" class="size-3.5" />
									<span>Reopened {t.reopenCount}</span>
								</span>
							{/if}
						</div>

						<h2
							id={embedded ? 'work-detail-title' : 'work-detail-heading'}
							tabindex="-1"
							class="font-[family-name:var(--font-display)] text-[length:var(--fs-xl)] leading-[1.2] font-[var(--fw-display)] tracking-[var(--ls-display)] text-fg [font-optical-sizing:auto] [overflow-wrap:anywhere] focus:outline-none"
						>
							{t.title}
						</h2>

						{#if t.needsMe && !runCarriesNeedsMe(t.run, t.needsMe)}
							<p class="text-sm/6 text-warning-text-strong" data-testid="detail-needs-me">
								{t.needsMe.text}
								{#if t.needsMe.inboxItemId}
									<a
										href={resolve(inboxItemHref(t.needsMe.inboxItemId) as '/')}
										class="ml-2 font-medium text-link hover:underline"
									>
										Open Inbox item
									</a>
								{/if}
							</p>
						{/if}
						{#if t.status === 'blocked' && t.blockedReason}
							<p class="text-sm/6 text-danger-text" data-testid="detail-blocked-reason">
								Blocked: {t.blockedReason}
							</p>
						{/if}
					</div>

					{#if !isStale && t.can.edit}
						<div class="flex flex-wrap items-center gap-2">
							{#if isOpen(t.status)}
								<label class="sr-only" for="{uid}-status-select">Status</label>
								<select
									id="{uid}-status-select"
									value={t.status}
									disabled={statusBusy}
									onchange={(e) => changeStatus(t, e.currentTarget as HTMLSelectElement)}
									class="w-auto {selectClass}"
									data-testid="detail-status-select"
								>
									<option value="todo">To do</option>
									<option value="in_progress">In progress</option>
									<option value="blocked">Blocked…</option>
									<option value="done">Done…</option>
									<option value="cancelled">Cancelled…</option>
								</select>

								<Button
									type="button"
									variant="outline"
									size="sm"
									class={mobileButton}
									onclick={() => {
										closeKind = 'done';
										closeOpen = true;
									}}>Close as…</Button
								>
							{:else}
								<Button
									type="button"
									variant="outline"
									size="sm"
									class={mobileButton}
									onclick={() => (reopenOpen = true)}>Reopen…</Button
								>
							{/if}

							{#if !editing}
								<Button
									type="button"
									variant="outline"
									size="sm"
									class={mobileButton}
									onclick={() => startEdit(t)}>Edit</Button
								>
							{/if}
						</div>
					{/if}
				</div>
			</header>

			<!-- Two-column body: main column + side column (container-responsive when embedded in WorkReadingPanel) -->
			<div
				class="grid gap-6 {gutters} py-6 {embedded
					? 'work-detail-embedded-grid'
					: 'lg:grid-cols-[minmax(0,1fr)_22rem]'}"
			>
				<div class="flex min-w-0 flex-col gap-6">
					{#if draftIdeation}
						<div
							class="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-brand/10 px-4 py-3 text-sm/6 ring-1 ring-brand/30"
							data-testid="draft-ideation-banner"
						>
							<div class="min-w-0 flex-1">
								<p class="font-semibold text-fg">Draft · Ideation phase</p>
								<p class="text-xs/5 text-fg-secondary">
									Agents cannot pick this up yet. Comments posted here stay folded in Ideation
									history once published — publishing keeps your exact spec with no AI rewrite.
								</p>
							</div>
							{#if !isStale && t.can.edit}
								<Button
									type="button"
									size="sm"
									class={mobileButton}
									disabled={publishBusy}
									onclick={() => void publishDraftTask(t)}
									data-testid="publish-draft-btn"
								>
									{publishBusy ? 'Publishing…' : 'Publish to To do'}
								</Button>
							{/if}
						</div>
					{/if}

					<!-- Edit title & description inline form -->
					{#if editing}
						<form
							class="flex flex-col gap-3 rounded-xl bg-surface-raised p-4 outline-1 -outline-offset-1 outline-line"
							onsubmit={(e) => saveEdit(e, t)}
							novalidate
						>
							<div>
								<Label for="{uid}-edit-title" class="block text-sm/6 font-medium text-fg">
									Title
								</Label>
								<Input
									id="{uid}-edit-title"
									bind:value={editTitle}
									maxlength={120}
									disabled={editBusy}
									class="mt-1.5 {inputClass}"
								/>
							</div>
							<div>
								<Label for="{uid}-edit-desc" class="block text-sm/6 font-medium text-fg">
									Description
								</Label>
								<textarea
									id="{uid}-edit-desc"
									rows={4}
									bind:value={editDesc}
									disabled={editBusy}
									class="mt-1.5 {textareaClass}"></textarea>
							</div>
							{#if editError}
								<p class={errorClass} role="alert">{editError}</p>
							{/if}
							<div class="flex justify-end gap-2">
								<Button
									type="button"
									variant="outline"
									size="sm"
									class={mobileButton}
									disabled={editBusy}
									onclick={() => (editing = false)}>Cancel</Button
								>
								<Button type="submit" size="sm" class={mobileButton} disabled={editBusy}>
									{editBusy ? 'Saving…' : 'Save changes'}
								</Button>
							</div>
						</form>
					{:else if t.type === 'task'}
						<section
							aria-labelledby="{uid}-desc-heading"
							class="flex flex-col gap-2 rounded-xl bg-surface-raised p-4 outline-1 -outline-offset-1 outline-line"
						>
							<h3 id="{uid}-desc-heading" class="text-[0.9375rem]/6 font-semibold text-fg">
								Description
							</h3>
							{#if displayDescription}
								<p
									class="whitespace-pre-wrap text-[0.9375rem]/6 text-fg-body [overflow-wrap:anywhere]"
								>
									{displayDescription}
								</p>
							{:else}
								<p class="text-[0.9375rem]/6 text-fg-muted">No description yet.</p>
							{/if}
						</section>
					{/if}

					<!-- Bug-specific sections -->
					{#if t.type === 'bug' && t.bug}
						<BugSection
							{organizationId}
							task={t}
							bug={t.bug}
							{choices}
							stale={isStale}
							oncreatefix={() => (createFixOpen = true)}
							onchanged={() => reloadDetail()}
						/>
					{/if}

					<!-- Request-specific sections -->
					{#if t.type === 'request' && t.request}
						<RequestSection
							{organizationId}
							task={t}
							request={t.request}
							stale={isStale}
							onchanged={() => reloadDetail()}
						/>
					{/if}

					<ChecklistSection
						{organizationId}
						taskId={t.id}
						steps={t.steps}
						canEdit={t.can.edit}
						stale={isStale}
						onchanged={() => reloadDetail()}
					/>

					<WorkDetailOutputAndWhy
						{organizationId}
						task={t}
						stale={isStale}
						onchanged={() => reloadDetail()}
					/>

					<!-- Shared discussion & Private notes -->
					{#key `${commentScope}:${t.id}`}
						<DiscussionSection
							{organizationId}
							taskId={t.id}
							taskRef={t.ref}
							isDraftIdeation={draftIdeation}
							comments={t.comments}
							canComment={t.can.edit}
							stale={isStale}
							scope={commentScope}
							{isCurrentComment}
							onsharedchanged={refreshDiscussion}
						/>
					{/key}

					<WorkDetailActivity activity={t.activity} headingId={`${uid}-activity-heading`} />
				</div>

				<!-- Side column -->
				<WorkSideColumn
					{organizationId}
					task={t}
					{choices}
					stale={isStale}
					onchanged={() => reloadDetail()}
				/>
			</div>

			<WorkDetailDialogs
				{organizationId}
				task={t}
				bind:closeOpen
				initialCloseKind={closeKind}
				bind:reopenOpen
				bind:blockOpen
				onchanged={() => reloadDetail()}
			/>

			{#if t.type === 'bug'}
				{#key t.id}
					<CaptureDialog
						bind:open={createFixOpen}
						{organizationId}
						initialType="task"
						projectId={t.project?.id ?? null}
						fixesTaskId={t.id}
						contextLabel="Creating a fix task linked to Bug {t.ref} ({t.title})."
						oncreated={() => reloadDetail()}
					/>
				{/key}
			{/if}
		{/if}
	{/snippet}
</Loaded>

<style>
	.work-detail-embedded-grid {
		grid-template-columns: minmax(0, 1fr);
	}
	@container work-reading (min-width: 56rem) {
		.work-detail-embedded-grid {
			grid-template-columns: minmax(0, 1fr) 22rem;
		}
	}
</style>
