<!--
  @component
  Distinct Shared discussion (public comments) and Private task notes tabs on /work/[ref]
  (work-items-ux §7.1, feature-requests-ux §3, ADR-0031, PN-01..06).
  Private notes render in their own visually distinct PrivateNotesPane component backed by the
  separate private-note store.
-->
<script module lang="ts">
	import type { StagedAttachment } from '$lib/components/attachments/model';

	interface WorkCommentAttempt {
		taskId: string;
		body: string;
		draftBody: string;
		attachmentIds: string[];
		files: StagedAttachment[];
		operationId: string;
	}

	export class WorkCommentSubmission {
		attempt = $state.raw<WorkCommentAttempt>();
		busy = $state(false);
		readonly scope: string;

		constructor(scope: string) {
			this.scope = scope;
		}
	}

	export interface WorkCommentOrigin {
		submission: WorkCommentSubmission;
		taskId: string;
	}
</script>

<script lang="ts">
	import AttachmentField from '$lib/components/attachments/AttachmentField.svelte';
	import AttachmentGallery from '$lib/components/attachments/AttachmentGallery.svelte';
	import { revokeStagedPreviews, stagedUploadIds } from '$lib/components/attachments/model';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { TASK_COMMENT_ATTACHMENTS_MAX } from '$lib/platform/http/attachments';
	import { onDestroy } from 'svelte';
	import { toast } from 'svelte-sonner';
	import { Button } from '$lib/components/ui/button';
	import { errorClass, mobileButton, textareaClass } from '$lib/components/classes';
	import { workItemsApi } from '../../api';
	import { taskWriteFailure } from '../task-write-failure';
	import {
		cleanCommentDisplayBody,
		formatIdeationCommentBody,
		splitIdeationComments
	} from '../../ideation';
	import { when } from '../../present';
	import type { Comment } from '../../types';
	import WorkIcon from '../../components/WorkIcon.svelte';
	import PrivateNotesPane from './PrivateNotesPane.svelte';

	let {
		organizationId,
		taskId,
		taskRef = '',
		isDraftIdeation = false,
		comments,
		canComment = true,
		stale = false,
		submission,
		onsharedchanged
	}: {
		organizationId: string;
		taskId: string;
		taskRef?: string;
		isDraftIdeation?: boolean;
		comments: Comment[];
		canComment?: boolean;
		stale?: boolean;
		submission: WorkCommentSubmission;
		onsharedchanged: (origin?: WorkCommentOrigin) => void;
	} = $props();

	const uid = $props.id();
	const panes = ['shared', 'private'] as const;
	type Pane = (typeof panes)[number];
	let activePane = $state<Pane>('shared');
	let showIdeation = $state(false);

	const split = $derived(splitIdeationComments(comments));
	const visibleComments = $derived(isDraftIdeation ? comments : split.execution);

	// Shared discussion state
	let commentBody = $state('');
	let files = $state.raw<StagedAttachment[]>([]);
	let attachmentField = $state<ReturnType<typeof AttachmentField>>();
	const unconfirmedComment = $derived(
		submission.attempt?.taskId === taskId ? submission.attempt : undefined
	);
	const attachmentIds = $derived(stagedUploadIds(files));
	const filesPending = $derived(attachmentIds.length !== files.length);
	let mounted = true;
	onDestroy(() => {
		mounted = false;
		revokeStagedPreviews(files);
	});
	const commentBusy = $derived(!!unconfirmedComment && submission.busy);
	const commentLocked = $derived(!!unconfirmedComment);
	let commentError = $state<string>();
	const displayedError = $derived(
		commentError ??
			(unconfirmedComment && !commentBusy
				? 'Comment not confirmed. Retry this comment to recover the original result.'
				: undefined)
	);

	function commentKindLabel(kind: Comment['kind'], isIdeation = false): string {
		if (isIdeation) return 'Ideation';
		if (kind === 'question') return 'Question';
		if (kind === 'answer') return 'Answer';
		return 'Shared comment';
	}

	function handleTabKey(event: KeyboardEvent, index: number) {
		if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
		let next: number | undefined;
		if (event.key === 'ArrowRight') next = (index + 1) % panes.length;
		else if (event.key === 'ArrowLeft') next = (index - 1 + panes.length) % panes.length;
		else if (event.key === 'Home') next = 0;
		else if (event.key === 'End') next = panes.length - 1;
		if (next === undefined) return;
		event.preventDefault();
		const targetPane = panes[next];
		activePane = targetPane;
		(event.currentTarget as HTMLElement | null)?.parentElement
			?.querySelector<HTMLButtonElement>(`#${CSS.escape(`${uid}-tab-${targetPane}`)}`)
			?.focus();
	}

	function clearComment() {
		if (attachmentField) attachmentField.clear();
		else revokeStagedPreviews(files);
		files = [];
		if (submission.attempt?.taskId === taskId) submission.attempt = undefined;
		commentBody = '';
		commentError = undefined;
	}

	async function postComment(event: SubmitEvent) {
		event.preventDefault();
		if (commentBusy || stale || !canComment || filesPending) return;
		const original = unconfirmedComment;
		const body = commentBody.trim();
		if (!original && !body && !attachmentIds.length) {
			commentError = 'Write a comment first.';
			return;
		}
		const current = submission;
		const notify = onsharedchanged;
		const ideation = isDraftIdeation;
		const attempt = original ?? {
			taskId,
			body: ideation ? formatIdeationCommentBody(body) : body,
			draftBody: commentBody,
			attachmentIds,
			files: files.map((item) => ({ ...item, previewUrl: undefined })),
			operationId: appSession.newOperationId()
		};
		current.attempt = attempt;
		current.busy = true;
		commentError = undefined;
		try {
			await workItemsApi.comment(organizationId, attempt.taskId, attempt.body, {
				attachmentIds: attempt.attachmentIds,
				operationId: attempt.operationId
			});
			if (current.attempt !== attempt) return;
			current.attempt = undefined;
			if (mounted && submission === current && taskId === attempt.taskId) {
				clearComment();
				toast.success(ideation ? 'Ideation comment posted.' : 'Shared comment posted.');
			}
			notify({ submission: current, taskId: attempt.taskId });
		} catch (e) {
			if (current.attempt !== attempt) return;
			const failure = taskWriteFailure(
				e,
				attempt.attachmentIds,
				files.length ? files : attempt.files
			);
			if (failure.uncertain) return;
			const active = mounted && submission === current && taskId === attempt.taskId;
			if (failure.files ? active : !original) current.attempt = undefined;
			if (active) {
				if (failure.files) {
					files = failure.files;
					commentBody = attempt.draftBody;
				}
				commentError = failure.message;
			}
		} finally {
			if (!current.attempt || current.attempt === attempt) current.busy = false;
		}
	}
</script>

<section
	aria-labelledby="{uid}-heading"
	class="flex min-w-0 flex-col gap-4 rounded-xl bg-surface-raised p-4 outline-1 -outline-offset-1 outline-line"
	data-testid="discussion-section"
>
	<div class="flex flex-wrap items-center justify-between gap-3 border-b border-line-subtle pb-3">
		<h3 id="{uid}-heading" class="text-sm/6 font-semibold text-fg">Discussion and notes</h3>
		<div role="tablist" aria-label="Discussion and private notes" class="flex flex-wrap gap-1.5">
			<button
				id="{uid}-tab-shared"
				type="button"
				role="tab"
				aria-selected={activePane === 'shared'}
				aria-controls="{uid}-panel"
				tabindex={activePane === 'shared' ? 0 : -1}
				onclick={() => (activePane = 'shared')}
				onkeydown={(e) => handleTabKey(e, 0)}
				class="rounded-md px-3 py-1.5 text-xs/5 font-medium focus-visible:outline-2 focus-visible:outline-focus max-[639px]:min-h-11 {activePane ===
				'shared'
					? 'bg-surface-overlay text-fg'
					: 'text-fg-secondary hover:text-fg'}"
			>
				Shared discussion ({comments.length})
			</button>
			<button
				id="{uid}-tab-private"
				type="button"
				role="tab"
				aria-selected={activePane === 'private'}
				aria-controls="{uid}-panel"
				tabindex={activePane === 'private' ? 0 : -1}
				onclick={() => (activePane = 'private')}
				onkeydown={(e) => handleTabKey(e, 1)}
				class="inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs/5 font-medium focus-visible:outline-2 focus-visible:outline-focus max-[639px]:min-h-11 {activePane ===
				'private'
					? 'bg-surface-sunken text-fg ring-1 ring-brand/40'
					: 'text-fg-secondary hover:text-fg'}"
			>
				<WorkIcon name="lock" class="size-3.5 text-brand-text" />
				<span>Private notes</span>
			</button>
		</div>
	</div>

	<div
		id="{uid}-panel"
		role="tabpanel"
		aria-labelledby="{uid}-tab-{activePane}"
		class="flex min-w-0 flex-col gap-4"
	>
		{#if activePane === 'shared'}
			<p class="text-xs/5 text-fg-muted">
				{#if isDraftIdeation}
					Ideation comments — folded out of the default execution stream once this draft is
					published.
				{:else}
					Execution comments — visible to everyone who can read this work item, including agents.
				{/if}
			</p>

			{#if !isDraftIdeation && split.ideation.length > 0}
				<div
					class="flex flex-col gap-2 rounded-lg bg-surface p-3 outline-1 -outline-offset-1 outline-line-subtle"
					data-testid="ideation-archive-section"
				>
					<div class="flex flex-wrap items-center justify-between gap-2">
						<button
							type="button"
							aria-expanded={showIdeation}
							onclick={() => (showIdeation = !showIdeation)}
							class="inline-flex items-center gap-1.5 text-xs/5 font-semibold text-fg-secondary hover:text-fg"
							data-testid="toggle-ideation-comments"
						>
							<span
								>{showIdeation ? 'Hide ideation' : `Show ideation (${split.ideation.length})`}</span
							>
						</button>
						{#if taskRef}
							<code class="font-mono text-[11px]/4 text-fg-muted">
								agent-os task view {taskRef} --include-ideation
							</code>
						{/if}
					</div>
					{#if showIdeation}
						<ul role="list" class="flex flex-col gap-2 pt-1" data-testid="ideation-comments">
							{#each split.ideation as ic (ic.id)}
								<li
									class="flex flex-col gap-1 rounded-md bg-surface-raised p-2.5 outline-1 -outline-offset-1 outline-line-subtle"
								>
									<div class="flex flex-wrap items-baseline justify-between gap-2 text-xs/5">
										<div class="flex flex-wrap items-center gap-1.5">
											<span class="font-semibold text-fg">{ic.author.name}</span>
											<span class="rounded bg-surface-overlay px-1.5 py-0.5 text-fg-muted">
												{commentKindLabel(ic.kind, true)}
											</span>
										</div>
										<time class="text-fg-muted" datetime={ic.at}>{when(ic.at)}</time>
									</div>
									<p
										class="whitespace-pre-wrap text-sm/6 text-fg-secondary [overflow-wrap:anywhere]"
									>
										{cleanCommentDisplayBody(ic.body)}
									</p>
									{#if ic.attachments?.length}<AttachmentGallery
											attachments={ic.attachments}
											{organizationId}
											compact
											lazy
										/>{/if}
								</li>
							{/each}
						</ul>
					{/if}
				</div>
			{/if}

			{#if visibleComments.length === 0}
				<p class="text-sm/6 text-fg-muted">
					{isDraftIdeation ? 'No ideation comments yet.' : 'No shared comments yet.'}
				</p>
			{:else}
				<ul role="list" class="flex flex-col gap-3" data-testid="shared-comments">
					{#each visibleComments as c (c.id)}
						<li
							class="flex flex-col gap-1 rounded-lg bg-surface p-3 outline-1 -outline-offset-1 outline-line-subtle"
						>
							<div class="flex flex-wrap items-baseline justify-between gap-2 text-xs/5">
								<div class="flex flex-wrap items-center gap-1.5">
									<span class="font-semibold text-fg">{c.author.name}</span>
									<span class="text-fg-muted">
										{c.author.kind === 'agent' ? 'Agent' : 'Person'}
									</span>
									<span class="rounded bg-surface-overlay px-1.5 py-0.5 text-fg-secondary">
										{commentKindLabel(c.kind, isDraftIdeation)}
									</span>
								</div>
								<time class="text-fg-muted" datetime={c.at}>{when(c.at)}</time>
							</div>
							<p class="whitespace-pre-wrap text-sm/6 text-fg-body [overflow-wrap:anywhere]">
								{cleanCommentDisplayBody(c.body)}
							</p>
							{#if c.attachments?.length}<AttachmentGallery
									attachments={c.attachments}
									{organizationId}
									compact
									lazy
								/>{/if}
						</li>
					{/each}
				</ul>
			{/if}

			{#if !stale && canComment}
				<form
					class="flex flex-col gap-2"
					onsubmit={postComment}
					onpaste={(event) => attachmentField?.paste(event)}
					ondragover={(event) => attachmentField?.dragover(event)}
					ondrop={(event) => attachmentField?.drop(event)}
					novalidate
				>
					<label for="{uid}-comment" class="text-xs/5 font-medium text-fg">
						{isDraftIdeation ? 'Add an ideation comment' : 'Add a shared comment'}
					</label>
					<textarea
						id="{uid}-comment"
						rows={3}
						value={unconfirmedComment?.draftBody ?? commentBody}
						oninput={(event) => (commentBody = event.currentTarget.value)}
						disabled={commentLocked}
						aria-invalid={displayedError ? 'true' : undefined}
						aria-describedby={displayedError ? `${uid}-comment-err` : undefined}
						placeholder={isDraftIdeation
							? 'Discuss scope, tradeoffs, or open questions before publishing…'
							: 'Share an update, question or decision…'}
						class={textareaClass}></textarea>
					{#if displayedError}
						<p id="{uid}-comment-err" class={errorClass} role="alert">{displayedError}</p>
					{/if}
					{#if unconfirmedComment?.attachmentIds.length && files.length === 0}
						<p class="text-xs/5 text-fg-muted">
							Attachments from the original comment are included in the retry.
						</p>
					{/if}
					<AttachmentField
						bind:this={attachmentField}
						bind:items={files}
						{organizationId}
						disabled={commentLocked}
						maxItems={TASK_COMMENT_ATTACHMENTS_MAX}
						retainPreviewsOnUnmount
					/>
					<div class="flex flex-wrap justify-end gap-2">
						{#if unconfirmedComment}
							<Button
								type="button"
								size="sm"
								variant="outline"
								class={mobileButton}
								disabled={commentBusy}
								onclick={clearComment}>Start a new comment</Button
							>
						{/if}
						<Button
							type="submit"
							size="sm"
							class={mobileButton}
							disabled={commentBusy || filesPending}
						>
							{commentBusy
								? 'Posting…'
								: unconfirmedComment
									? 'Retry comment'
									: isDraftIdeation
										? 'Post ideation comment'
										: 'Post shared comment'}
						</Button>
					</div>
				</form>
			{/if}
		{:else}
			<PrivateNotesPane {organizationId} {taskId} {stale} {onsharedchanged} />
		{/if}
	</div>
</section>
