import {
	revokeStagedPreviews,
	stagedUploadIds,
	type StagedAttachment
} from '$lib/components/attachments/model';
import { newId } from '$lib/modules/organization/commands';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { withAssigneePresence } from '../../assignee-presence.svelte';
import { splitSteps } from '../../present';
import { taskWriteFailure } from '../task-write-failure';
import type { Choices, Priority, Severity, TaskType } from '../../types';
import {
	buildCapturePayload,
	buildExistingComment,
	classifyChoicesError,
	type ChecklistRemainder,
	type ChoicesState
} from './capture-helpers';

export type CapturePayload = ReturnType<typeof buildCapturePayload> & { attachmentIds: string[] };

export class CaptureDraft {
	type = $state<TaskType>('task');
	title = $state('');
	description = $state('');
	whatHappened = $state('');
	expected = $state('');
	steps = $state('');
	environment = $state('');
	severity = $state<Severity | null>(null);
	priority = $state<Priority>('normal');
	chosenProjectId = $state('');
	chosenTeamId = $state('');
	assignedTeamId = $state('');
	assigneeId = $state('');
	labels = $state('');
	createMore = $state(false);
	draftSteps = $state<string[]>([]);
	stepInput = $state('');
	mentionedIds = $state<string[]>([]);
	files = $state.raw<StagedAttachment[]>([]);
	choices = $state.raw<Choices | null>(null);
	choicesState = $state<ChoicesState>('loading');
	choicesMessage = $state('');
	busy = $state(false);
	checking = $state(false);
	addingId = $state<string | null>(null);
	operationId = $state('');
	unconfirmedCreate = $state.raw<{ payload: CapturePayload; replay: boolean }>();
	addAttempt = $state.raw<ReturnType<typeof buildExistingComment>>();
	fieldErrors = $state<Record<string, string | undefined>>({});
	formError = $state<string | undefined>();
	checklistRecovery = $state.raw<{ taskRef: string } & ChecklistRemainder>();
	#savedListener?: (message: string) => void;
	#choicesLoad?: AbortController;

	/**
	 * Loads what the dialog can file into, then preselects `projectId()` when offered, else a lone team. A newer
	 * load, a scope-changing `reset`, `dispose` or the session ending aborts it; an answer that arrives once
	 * `current()` is false (another draft or organization took over) changes nothing.
	 */
	async loadChoices(
		load: (signal: AbortSignal) => Promise<Choices>,
		projectId: () => string | null,
		current: () => boolean
	) {
		this.dispose();
		const request = new AbortController();
		this.#choicesLoad = request;
		const stopSessionEnd = appSession.onSessionEnded(() => this.dispose());
		const live = () => !request.signal.aborted && current();
		this.choicesState = 'loading';
		this.choicesMessage = '';
		try {
			const loaded = await load(request.signal);
			if (!live()) return;
			this.choices = loaded;
			this.choicesState = 'ready';
			const preferred = projectId();
			if (preferred && loaded.projects.some((p) => p.id === preferred)) {
				this.chosenProjectId = preferred;
			} else if (!this.chosenProjectId && !this.chosenTeamId && loaded.teams.length === 1) {
				this.chosenTeamId = loaded.teams[0].id;
			}
		} catch (e) {
			if (!live()) return;
			const classified = classifyChoicesError(e);
			this.choices = null;
			this.choicesState = classified.state;
			this.choicesMessage = classified.message;
		} finally {
			stopSessionEnd();
			if (this.#choicesLoad === request) this.#choicesLoad = undefined;
		}
	}

	/** The loaded choices with the office's presence words for the Assignee list. */
	presentChoices(organizationId: string) {
		return withAssigneePresence(this.choices, organizationId);
	}

	/** Aborts the in-flight choices load; the dialog calls it on unmount. */
	dispose() {
		this.#choicesLoad?.abort();
		this.#choicesLoad = undefined;
	}

	get checklistInput() {
		return [...this.draftSteps, ...splitSteps(this.stepInput)];
	}

	preserveChecklist(taskRef: string, remainder: ChecklistRemainder) {
		this.clearFiles();
		this.checklistRecovery = { taskRef, ...remainder };
	}

	editRejectedChecklistStep(text: string) {
		const recovery = this.checklistRecovery;
		if (recovery?.rejectedStep) {
			this.checklistRecovery = { ...recovery, rejectedStep: { ...recovery.rejectedStep, text } };
		}
	}

	payload(
		operationId: string,
		effectiveTeamId: string,
		fixesTaskId?: string,
		relatesToTaskId?: string
	): CapturePayload {
		const {
			type,
			title,
			description,
			whatHappened,
			expected,
			steps,
			environment,
			chosenProjectId,
			assignedTeamId,
			assigneeId,
			priority,
			severity,
			labels
		} = this;
		return {
			...buildCapturePayload({
				operationId,
				type,
				title,
				description,
				whatHappened,
				expected,
				steps,
				environment,
				chosenProjectId,
				effectiveTeamId,
				assignedTeamId,
				assigneeId,
				priority,
				severity,
				labels,
				fixesTaskId,
				relatesToTaskId
			}),
			attachmentIds: stagedUploadIds(this.files)
		};
	}

	createFailed(cause: unknown, payload: CapturePayload): string | undefined {
		const failure = taskWriteFailure(cause, payload.attachmentIds, this.files);
		if (failure.uncertain) {
			const replay = failure.ambiguous || payload.attachmentIds.length > 0;
			this.unconfirmedCreate = { payload, replay };
			this.formError = replay
				? 'Save not confirmed. Retry this save to recover the original result.'
				: "Save not confirmed (Unsaved). Check status so we don't create a duplicate item.";
			return;
		}
		if (failure.files) {
			this.files = failure.files;
			this.unconfirmedCreate = undefined;
		}
		if (!this.unconfirmedCreate) this.operationId = newId();
		if (!this.unconfirmedCreate && failure.field) {
			this.fieldErrors = { [failure.field]: failure.message };
			return failure.field;
		}
		this.formError = failure.message;
	}

	addFailed(cause: unknown, attempt: ReturnType<typeof buildExistingComment>) {
		const failure = taskWriteFailure(cause, attempt.attachmentIds, this.files);
		if (failure.files) this.files = failure.files;
		this.addAttempt = failure.uncertain ? attempt : failure.files ? undefined : this.addAttempt;
		this.formError = failure.uncertain
			? 'Comment save not confirmed. Retry to recover the original result.'
			: failure.message;
	}

	discardAttempt() {
		this.unconfirmedCreate = undefined;
		this.checklistRecovery = undefined;
		this.addAttempt = undefined;
		this.formError = undefined;
		this.operationId = newId();
	}

	reset(preserveScope: boolean, projectId: string | null) {
		// Create-more keeps the scope, so the choices it is still loading stay wanted.
		if (!preserveScope) this.dispose();
		this.checklistRecovery = undefined;
		this.title = '';
		this.description = '';
		this.whatHappened = '';
		this.expected = '';
		this.steps = '';
		this.environment = '';
		this.severity = null;
		this.priority = 'normal';
		this.labels = '';
		if (!preserveScope) {
			this.chosenProjectId = projectId ?? '';
			this.chosenTeamId = '';
			this.assignedTeamId = '';
			this.assigneeId = '';
		}
		this.draftSteps = [];
		this.stepInput = '';
		this.mentionedIds = [];
		this.addAttempt = undefined;
		this.operationId = newId();
	}

	clearErrors() {
		this.fieldErrors = {};
		this.formError = undefined;
	}

	observeSaved(listener: (message: string) => void): () => void {
		this.#savedListener = listener;
		return () => {
			if (this.#savedListener === listener) this.#savedListener = undefined;
		};
	}

	completeWhileAway(message: string) {
		this.clearFiles();
		this.#savedListener?.(message);
	}

	clearFiles() {
		revokeStagedPreviews(this.files);
		this.files = [];
	}
}
