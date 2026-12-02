import {
	markInterruptedUploads,
	revokeStagedPreviews,
	stagedUploadIds,
	type StagedAttachment
} from '$lib/components/attachments/model';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { toast } from 'svelte-sonner';
import { workItemsApi } from '../../api';
import { formatIdeationCommentBody } from '../../ideation';
import { taskWriteFailure } from '../task-write-failure';
import type { createWorkDraftRegistry } from '../work-draft-registry';

interface WorkCommentAttempt {
	taskId: string;
	body: string;
	draftBody: string;
	attachmentIds: string[];
	files: StagedAttachment[];
	operationId: string;
}

interface WorkCommentRecovery {
	body: string;
	files: StagedAttachment[];
	message: string;
}

export class WorkCommentSubmission {
	attempt = $state.raw<WorkCommentAttempt>();
	recovery = $state.raw<WorkCommentRecovery>();
	attemptError = $state<string>();
	busy = $state(false);
	#view?: () => boolean;

	observeSaved(view: () => boolean) {
		this.#view = view;
		const owns = () => this.#view === view;
		return {
			owns,
			release: () => {
				if (!owns()) return false;
				this.#view = undefined;
				return true;
			}
		};
	}

	notifySaved() {
		return this.#view?.() ?? false;
	}

	clearFiles() {
		if (this.recovery) revokeStagedPreviews(this.recovery.files);
		this.recovery = undefined;
		this.attempt = undefined;
		this.attemptError = undefined;
		this.busy = false;
	}
}

export interface WorkCommentOrigin {
	taskId: string;
	scope: string;
}

type HeldWorkComments = ReturnType<typeof createWorkDraftRegistry<WorkCommentSubmission>>;

/** The comment form's props and attachment field, read live. */
export interface WorkCommentView {
	readonly organizationId: string;
	readonly isDraftIdeation: boolean;
	readonly stale: boolean;
	readonly canComment: boolean;
	readonly field: { clear(): void } | undefined;
	readonly isCurrentComment: (origin: WorkCommentOrigin) => boolean;
	readonly onsharedchanged: (origin?: WorkCommentOrigin) => void;
}

function snapshotFiles(items: StagedAttachment[]): StagedAttachment[] {
	return items.map((item) => ({ ...item, previewUrl: undefined }));
}

/**
 * One mounted shared-comment form: its draft, posting, retry with the original operation ID and
 * recovery. The submission it posts through can be `held` past unmount, so a post still in flight lands.
 */
export class WorkCommentComposer {
	readonly submission: WorkCommentSubmission;
	#draftBody = $state('');
	#draftFiles = $state.raw<StagedAttachment[]>([]);
	#error = $state<string>();
	#mounted = true;
	#view: WorkCommentView;
	#owner: WorkCommentOrigin;
	#held: HeldWorkComments | undefined;
	#saved: ReturnType<WorkCommentSubmission['observeSaved']>;
	readonly attempt = $derived.by(() => this.submission.attempt);
	readonly body = $derived.by(() => this.submission.recovery?.body ?? this.#draftBody);
	readonly files = $derived.by(
		() =>
			this.submission.recovery?.files ??
			(this.#draftFiles.length ? this.#draftFiles : (this.attempt?.files ?? []))
	);
	readonly #attachmentIds = $derived(stagedUploadIds(this.files));
	readonly filesPending = $derived(this.#attachmentIds.length !== this.files.length);
	readonly busy = $derived.by(() => !!this.attempt && this.submission.busy);
	readonly error = $derived.by(
		() =>
			this.#error ??
			this.submission.attemptError ??
			(this.attempt
				? this.busy
					? undefined
					: 'Comment not confirmed. Retry this comment to recover the original result.'
				: this.submission.recovery?.message)
	);

	constructor(view: WorkCommentView, owner: WorkCommentOrigin, held?: HeldWorkComments) {
		this.#view = view;
		this.#owner = owner;
		this.#held = held;
		this.submission = held?.get(view.organizationId, owner.taskId) ?? new WorkCommentSubmission();
		this.#saved = this.submission.observeSaved(() => {
			if (!this.#mounted || !view.isCurrentComment(owner)) return false;
			view.onsharedchanged(owner);
			return true;
		});
	}

	/** The form unmounts: a held recovery stays (uploads in flight become retryable), its previews go. */
	dispose() {
		this.#mounted = false;
		revokeStagedPreviews(this.#draftFiles);
		const detached = this.submission.recovery;
		if (this.#saved.release() && detached) {
			revokeStagedPreviews(detached.files);
			this.submission.recovery =
				this.#view.isCurrentComment(this.#owner) || this.#held?.contains(this.submission)
					? { ...detached, files: snapshotFiles(markInterruptedUploads(detached.files)) }
					: undefined;
		}
	}

	setFiles(next: StagedAttachment[]) {
		if (!this.#mounted) return;
		const recovery = this.submission.recovery;
		if (recovery) this.submission.recovery = { ...recovery, files: next };
		else this.#draftFiles = next;
	}

	setBody(body: string) {
		const recovery = this.submission.recovery;
		if (recovery) this.submission.recovery = { ...recovery, body };
		else this.#draftBody = body;
	}

	/** "Start a new comment", and the end of a posted one. */
	clear() {
		const view = this.#view;
		if (!this.#saved.owns() || !view.isCurrentComment(this.#owner)) return;
		if (view.field) view.field.clear();
		else revokeStagedPreviews(this.files);
		this.#draftFiles = [];
		this.#draftBody = '';
		this.submission.clearFiles();
		this.#held?.release(view.organizationId, this.#owner.taskId, this.submission);
		this.#error = undefined;
	}

	/** Posts the draft, or retries the unconfirmed comment with its original operation ID. */
	async post() {
		const view = this.#view;
		const owner = this.#owner;
		const submission = this.submission;
		if (
			this.busy ||
			view.stale ||
			!view.canComment ||
			this.filesPending ||
			!this.#saved.owns() ||
			!view.isCurrentComment(owner)
		)
			return;
		const original = this.attempt;
		const body = this.body.trim();
		if (!original && !body && !this.#attachmentIds.length) {
			this.#error = 'Write a comment first.';
			return;
		}
		const orgId = view.organizationId;
		const lease = this.#held?.hold(orgId, owner.taskId, submission);
		if (this.#held && !lease) return;
		const notify = view.onsharedchanged;
		const ideation = view.isDraftIdeation;
		const attempt = original ?? {
			taskId: owner.taskId,
			body: ideation ? formatIdeationCommentBody(body) : body,
			draftBody: this.body,
			attachmentIds: this.#attachmentIds,
			files: snapshotFiles(this.files),
			operationId: appSession.newOperationId()
		};
		const current = () =>
			submission.attempt === attempt && (lease?.owns() ?? view.isCurrentComment(owner));
		const attached = () => this.#mounted && this.#saved.owns() && view.isCurrentComment(owner);
		submission.attempt = attempt;
		submission.attemptError = undefined;
		submission.busy = true;
		this.#error = undefined;
		try {
			await workItemsApi.comment(orgId, attempt.taskId, attempt.body, {
				attachmentIds: attempt.attachmentIds,
				operationId: attempt.operationId
			});
			if (!current()) return;
			if (attached()) {
				this.clear();
				toast.success(ideation ? 'Ideation comment posted.' : 'Shared comment posted.');
				notify(owner);
			} else {
				submission.clearFiles();
				if (!submission.notifySaved()) notify(owner);
				lease?.release();
			}
		} catch (e) {
			if (!current()) return;
			const active = attached();
			const failure = taskWriteFailure(
				e,
				attempt.attachmentIds,
				active && this.files.length ? this.files : attempt.files
			);
			if (failure.uncertain) return;
			const retainedFiles = failure.files ?? (!original && !active ? attempt.files : undefined);
			if (retainedFiles) {
				if (active) this.#draftFiles = [];
				submission.recovery = {
					body: attempt.draftBody,
					files: retainedFiles,
					message: failure.message
				};
			} else submission.attemptError = failure.message;
			if (failure.files || !original) {
				submission.attempt = undefined;
				if (!submission.recovery) lease?.release();
			}
		} finally {
			if (!submission.attempt || submission.attempt === attempt) submission.busy = false;
		}
	}
}
