<!--
  @component
  Capture dialog for New task, Report a bug, New request, Create fix task and top-bar New › Work item
  (work-items-ux §4, §9; feature-requests-ux §1; BUG-2..9, TSK-5, RQS-1..3, RQS-13, RQS-17).
-->
<script lang="ts">
	import { onDestroy, tick } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { toast } from 'svelte-sonner';
	import { newId } from '$lib/modules/organization/commands';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import { useNotifications } from '$lib/platform/workspace/notifications.svelte';
	import { useShellAi } from '$lib/platform/workspace/shell-ai';
	import { useShellData } from '$lib/platform/workspace/shell-data-context';
	import { toAppError } from '$lib/proto';
	import {
		TASK_ATTACHMENTS_MAX,
		TASK_COMMENT_ATTACHMENTS_MAX
	} from '$lib/platform/http/attachments';
	import { Dialog, DialogContent } from '$lib/components/ui/dialog';
	import AttachmentField from '$lib/components/attachments/AttachmentField.svelte';
	import { useAttachmentOrgId } from '$lib/components/attachments/context';
	import {
		revokeStagedPreviews,
		stagedUploadIds,
		type StagedAttachment
	} from '$lib/components/attachments/model';
	import ConfirmDialog from '$lib/components/ConfirmDialog.svelte';
	import { workItemsApi } from '../../api';
	import { taskWriteFailure } from '../task-write-failure';
	import { withDraftIdeationMarker } from '../../ideation';
	import { TYPE_WORD, splitSteps, taskHref } from '../../present';
	import type { Choices, Priority, Severity, TaskRow, TaskType } from '../../types';
	import { assessTessIntakeRouting, buildTessDraftPrompt } from './composer-helpers';
	import {
		buildCapturePayload,
		buildExistingComment,
		classifyChoicesError,
		formatCaptureHeading,
		formatCaptureSubmitLabel,
		formatCreatedToast,
		getBugSubmitDisabledReason,
		persistDraftSteps,
		runTessIntakeBackground,
		scheduleSimilarSearch,
		validateCaptureDraft,
		type ChoicesState
	} from './capture-helpers';
	import CaptureBugFields from './CaptureBugFields.svelte';
	import CaptureChecklistField from './CaptureChecklistField.svelte';
	import CaptureChoicesBanner from './CaptureChoicesBanner.svelte';
	import CaptureDescriptionField from './CaptureDescriptionField.svelte';
	import CaptureFooter from './CaptureFooter.svelte';
	import CaptureHeader from './CaptureHeader.svelte';
	import CaptureTypePicker from './CaptureTypePicker.svelte';
	import CaptureTitleField from './CaptureTitleField.svelte';
	import CaptureScopeFields from './CaptureScopeFields.svelte';
	import CaptureSimilarList from './CaptureSimilarList.svelte';

	let {
		open = $bindable(false),
		organizationId,
		initialType = 'task',
		allowTypeSwitch = false,
		projectId = null,
		fixesTaskId,
		relatesToTaskId,
		contextLabel,
		oncreated,
		onadded
	}: {
		open: boolean;
		organizationId: string;
		initialType?: TaskType;
		/** True when opened from top-bar New › Work item so the user can choose Task, Bug or Request. */
		allowTypeSwitch?: boolean;
		/** Pre-selected project when opened inside a project page. */
		projectId?: string | null;
		fixesTaskId?: string;
		relatesToTaskId?: string;
		contextLabel?: string;
		oncreated?: (created: { id: string; ref: string; type: TaskType }) => void;
		onadded?: (ref: string) => void;
	} = $props();

	const uid = $props.id();
	const shellAi = useShellAi();
	const notifications = useNotifications();
	const getActiveOrgId = useAttachmentOrgId();
	let mounted = true;
	let shellData: ReturnType<typeof useShellData> | undefined;
	try {
		shellData = useShellData();
	} catch {
		shellData = undefined;
	}

	let type = $state<TaskType>('task');
	let title = $state('');
	let description = $state('');
	let whatHappened = $state('');
	let expected = $state('');
	let steps = $state('');
	let environment = $state('');
	let severity = $state<Severity | null>(null);
	let priority = $state<Priority>('normal');
	let chosenProjectId = $state('');
	let chosenTeamId = $state('');
	let assignedTeamId = $state('');
	let assigneeId = $state('');
	let createMore = $state(false);
	let draftSteps = $state<string[]>([]);
	let stepInput = $state('');
	let mentionedIds = $state<string[]>([]);
	let files = $state.raw<StagedAttachment[]>([]);
	let attachmentField = $state<ReturnType<typeof AttachmentField>>();
	const attachmentIds = $derived(stagedUploadIds(files));
	const filesPending = $derived(attachmentIds.length !== files.length);

	let choices = $state.raw<Choices | null>(null);
	let choicesState = $state<ChoicesState>('loading');
	let choicesMessage = $state('');
	const choicesUnavailable = $derived(choicesState !== 'ready');
	let similar = $state.raw<TaskRow[]>([]);
	let busy = $state(false);
	let checking = $state(false);
	let addingId = $state<string | null>(null);
	let operationId = $state('');
	let unconfirmedCreate = $state.raw<{
		payload: ReturnType<typeof currentPayload>;
		replay: boolean;
	}>();
	let addAttempt = $state.raw<ReturnType<typeof buildExistingComment>>();
	const unknownOpId = $derived(unconfirmedCreate?.payload.operationId ?? addAttempt?.operationId);
	const draftLocked = $derived(busy || !!addingId || checking || !!unknownOpId);
	let discardOpen = $state(false);
	let fieldErrors = $state<Record<string, string | undefined>>({});
	let formError = $state<string | undefined>();
	let titleInput = $state<HTMLInputElement | null>(null);
	let whatHappenedInput = $state<HTMLTextAreaElement | null>(null);
	let teamSelect = $state<HTMLSelectElement | null>(null);
	let descField = $state<ReturnType<typeof CaptureDescriptionField>>();
	let checklistField = $state<ReturnType<typeof CaptureChecklistField>>();

	const selectedProject = $derived(choices?.projects.find((p) => p.id === chosenProjectId) ?? null);
	const effectiveTeamId = $derived(selectedProject ? selectedProject.ownerTeam.id : chosenTeamId);
	const effectiveTeamName = $derived(
		selectedProject
			? selectedProject.ownerTeam.name
			: (choices?.teams.find((t) => t.id === chosenTeamId)?.name ?? '')
	);

	const dialogHeading = $derived(
		formatCaptureHeading(type, fixesTaskId, choices?.organizationName)
	);
	const isDirty = $derived(
		Boolean(
			title.trim() ||
			description.trim() ||
			whatHappened.trim() ||
			expected.trim() ||
			steps.trim() ||
			draftSteps.length ||
			files.length
		)
	);
	const bugSubmitDisabledReason = $derived(getBugSubmitDisabledReason(type, title, whatHappened));
	const submitLabel = $derived(formatCaptureSubmitLabel(type, busy, Boolean(assigneeId)));
	const selectedAssigneeName = $derived(choices?.employees.find((e) => e.id === assigneeId)?.name);
	const tessRouting = $derived(
		type !== 'bug' && title.trim()
			? assessTessIntakeRouting(title, description, draftSteps, selectedAssigneeName)
			: null
	);

	async function loadChoices() {
		choicesState = 'loading';
		choicesMessage = '';
		try {
			const loaded = await workItemsApi.choices(organizationId);
			choices = loaded;
			choicesState = 'ready';
			if (projectId && loaded.projects.some((p) => p.id === projectId)) {
				chosenProjectId = projectId;
			} else if (!chosenProjectId && !chosenTeamId && loaded.teams.length === 1) {
				chosenTeamId = loaded.teams[0].id;
			}
		} catch (e) {
			const classified = classifyChoicesError(e);
			choices = null;
			choicesState = classified.state;
			choicesMessage = classified.message;
		}
	}

	onDestroy(() => {
		mounted = false;
		revokeStagedPreviews(files);
	});
	const inCaptureScope = (orgId: string, generation = appSession.sessionGeneration) =>
		mounted &&
		generation === appSession.sessionGeneration &&
		organizationId === orgId &&
		(getActiveOrgId?.() ?? orgId) === orgId;

	function clearAttachments() {
		if (attachmentField) attachmentField.clear();
		else revokeStagedPreviews(files);
		files = [];
	}

	function resetDraftFields(preserveScope = false) {
		title = '';
		description = '';
		whatHappened = '';
		expected = '';
		steps = '';
		environment = '';
		severity = null;
		priority = 'normal';
		if (!preserveScope) {
			chosenProjectId = projectId ?? '';
			chosenTeamId = '';
			assignedTeamId = '';
			assigneeId = '';
		}
		draftSteps = [];
		stepInput = '';
		mentionedIds = [];
		clearAttachments();
		addAttempt = undefined;
		descField?.resetMentions();
		checklistField?.resetError();
		similar = [];
		fieldErrors = {};
		formError = undefined;
		operationId = newId();
	}

	function resetOnOpen(event: Event) {
		if (unknownOpId) return;
		type = initialType;
		createMore = false;
		resetDraftFields(false);
		void loadChoices();
		if (titleInput) {
			event.preventDefault();
			titleInput.focus();
		}
	}

	// Similar open bugs (after 3 title characters, up to 3) and similar open requests (up to 2).
	$effect(() => {
		similar = [];
		if (!open || (type !== 'bug' && type !== 'request')) return;
		const text = type === 'bug' ? title.trim() : `${title} ${description}`.trim();
		if (text.length < 3) return;
		return scheduleSimilarSearch(
			organizationId,
			{ type, text, projectId: chosenProjectId || null, teamId: effectiveTeamId || null },
			(rows) => (similar = rows)
		);
	});

	function handleOpenChange(next: boolean) {
		if (next || busy || addingId || checking) {
			open = true;
			return;
		}
		if (isDirty && !unknownOpId) {
			open = true;
			discardOpen = true;
			return;
		}
		open = false;
	}

	async function discardAttempt() {
		if (busy || addingId || checking) return;
		discardOpen = false;
		unconfirmedCreate = undefined;
		addAttempt = undefined;
		formError = undefined;
		operationId = newId();
		clearAttachments();
		open = false;
	}

	async function focusField(field: string) {
		await tick();
		if (field === 'title') titleInput?.focus();
		else if (field === 'whatHappened') whatHappenedInput?.focus();
		else if (field === 'team') teamSelect?.focus();
	}

	function currentPayload(op: string) {
		return {
			...buildCapturePayload({
				operationId: op,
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
				fixesTaskId,
				relatesToTaskId
			}),
			attachmentIds
		};
	}

	async function handleCreateError(e: unknown, payload: ReturnType<typeof currentPayload>) {
		const failure = taskWriteFailure(e, payload.attachmentIds, files);
		if (failure.uncertain) {
			const replay = failure.ambiguous || payload.attachmentIds.length > 0;
			unconfirmedCreate = { payload, replay };
			formError = replay
				? 'Save not confirmed. Retry this save to recover the original result.'
				: "Save not confirmed (Unsaved). Check status so we don't create a duplicate item.";
			return;
		}
		if (failure.files) {
			files = failure.files;
			unconfirmedCreate = undefined;
		}
		if (!unconfirmedCreate) operationId = newId();
		if (!unconfirmedCreate && failure.field) {
			fieldErrors = { [failure.field]: failure.message };
			await focusField(failure.field);
		} else formError = failure.message;
	}

	function askTessToScope() {
		if (!shellAi || draftLocked || files.length) return;
		const prompt = buildTessDraftPrompt(
			title,
			type === 'bug' ? whatHappened : description,
			draftSteps
		);
		open = false;
		shellAi.ask(prompt);
	}

	async function sendToTessAsync() {
		if (draftLocked || choicesUnavailable || type === 'bug' || files.length) return;
		fieldErrors = {};
		formError = undefined;
		const nextErrors = validateCaptureDraft({ type, title, whatHappened, effectiveTeamId });
		if (Object.keys(nextErrors).length > 0) {
			fieldErrors = nextErrors;
			await focusField(Object.keys(nextErrors)[0]);
			return;
		}
		const routing = assessTessIntakeRouting(title, description, draftSteps, selectedAssigneeName);
		const capturedTitle = title.trim();
		const capturedType = type;
		const stepsToAttach = [...draftSteps, ...(stepInput.trim() ? splitSteps(stepInput) : [])];
		const op = operationId || newId();
		const basePayload = currentPayload(op);
		const payload =
			routing.mode === 'draft'
				? { ...basePayload, description: withDraftIdeationMarker(basePayload.description) }
				: basePayload;
		const jobId = `tess-intake-${op}`;

		notifications?.startJob({
			id: jobId,
			title: `Refining: ${capturedTitle}`,
			step: routing.label,
			source: 'tess'
		});
		toast.message(`Sent "${capturedTitle}" to Tess — refining in background.`);

		if (createMore) {
			resetDraftFields(true);
			void tick().then(() => titleInput?.focus());
		} else {
			open = false;
		}

		const orgId = organizationId;
		await runTessIntakeBackground({
			organizationId: orgId,
			jobId,
			payload,
			stepsToAttach,
			capturedTitle,
			capturedType,
			mode: routing.mode,
			assigneeName: selectedAssigneeName,
			finishJob: (id, meta) => notifications?.finishJob(id, meta),
			failJob: (id, label, err, href) => notifications?.failJob(id, label, err, href),
			oncreated: (created) => inCaptureScope(orgId) && oncreated?.(created),
			onrefresh: () => inCaptureScope(orgId) && void shellData?.refresh()
		});
	}
	async function submit(event?: Event, retry?: ReturnType<typeof currentPayload>) {
		event?.preventDefault();
		if (busy || addingId || checking) return;
		if (!retry && (unknownOpId || choicesUnavailable || filesPending)) return;
		fieldErrors = {};
		formError = undefined;

		const nextErrors = retry
			? {}
			: validateCaptureDraft({ type, title, whatHappened, effectiveTeamId });
		if (Object.keys(nextErrors).length > 0) {
			fieldErrors = nextErrors;
			await focusField(Object.keys(nextErrors)[0]);
			return;
		}

		const stepsToAttach = [...draftSteps, ...(stepInput.trim() ? splitSteps(stepInput) : [])];
		busy = true;
		const payload = retry ?? currentPayload(operationId || newId());
		operationId = payload.operationId;
		const orgId = organizationId;
		const generation = appSession.sessionGeneration;
		try {
			const created = await workItemsApi.create(orgId, payload);
			if (!inCaptureScope(orgId, generation)) return;
			await persistDraftSteps(orgId, created.id, stepsToAttach);
			if (!inCaptureScope(orgId, generation)) return;
			unconfirmedCreate = undefined;
			toast.success(formatCreatedToast(type, created.ref, choices, assigneeId));
			oncreated?.({ ...created, type });
			if (createMore) {
				resetDraftFields(true);
				void tick().then(() => titleInput?.focus());
			} else {
				clearAttachments();
				open = false;
			}
		} catch (e) {
			if (inCaptureScope(orgId, generation)) await handleCreateError(e, payload);
		} finally {
			busy = false;
		}
	}
	async function checkSaveStatus() {
		if (addAttempt) return addToExisting();
		const attempt = unconfirmedCreate;
		if (!attempt || busy || checking) return;
		if (attempt.replay) return submit(undefined, attempt.payload);
		checking = true;
		const orgId = organizationId;
		try {
			const res = await workItemsApi.createOperation(orgId, attempt.payload.operationId);
			if (!inCaptureScope(orgId)) return;
			if (res.state === 'applied') {
				unconfirmedCreate = undefined;
				open = false;
				toast.success(`${TYPE_WORD[type]} ${res.ref} saved.`);
				oncreated?.({ id: res.id, ref: res.ref, type });
			} else if (res.state === 'not_applied') {
				unconfirmedCreate = undefined;
				formError = res.reason;
			} else {
				formError = 'Still waiting for confirmation from the office. Try Check status again.';
			}
		} catch (e) {
			if (inCaptureScope(orgId)) formError = toAppError(e).message;
		} finally {
			checking = false;
		}
	}
	async function addToExisting(row?: TaskRow) {
		if (busy || addingId || checking || unconfirmedCreate || filesPending) return;
		if (attachmentIds.length > TASK_COMMENT_ATTACHMENTS_MAX) {
			formError = `A comment can include up to ${TASK_COMMENT_ATTACHMENTS_MAX} attachments.`;
			return;
		}
		const attempt =
			addAttempt ??
			(row &&
				buildExistingComment(
					row.id,
					{ type, title, description, whatHappened, steps },
					attachmentIds
				));
		if (!attempt) return;
		const { taskId, ...change } = attempt;
		addingId = taskId;
		formError = undefined;
		const orgId = organizationId;
		const generation = appSession.sessionGeneration;
		try {
			const res = await workItemsApi.addToExisting(orgId, taskId, change);
			if (!inCaptureScope(orgId, generation)) return;
			addAttempt = undefined;
			clearAttachments();
			open = false;
			toast.success(`Added as a shared comment on ${res.ref}.`);
			onadded?.(res.ref);
			await goto(resolve(taskHref(res.ref) as '/'));
		} catch (e) {
			if (!inCaptureScope(orgId, generation)) return;
			const failure = taskWriteFailure(e, attempt.attachmentIds, files);
			if (failure.files) files = failure.files;
			addAttempt = failure.uncertain ? attempt : failure.files ? undefined : addAttempt;
			formError = failure.uncertain
				? 'Comment save not confirmed. Retry to recover the original result.'
				: failure.message;
		} finally {
			addingId = null;
		}
	}

	function handleFormKeydown(event: KeyboardEvent) {
		if (!(event.metaKey || event.ctrlKey) || event.key !== 'Enter') return;
		event.preventDefault();
		if (event.shiftKey || type === 'bug' || !notifications || files.length) {
			if (!bugSubmitDisabledReason) void submit();
		} else {
			void sendToTessAsync();
		}
	}
</script>

<Dialog bind:open onOpenChange={handleOpenChange}>
	<DialogContent
		onOpenAutoFocus={resetOnOpen}
		class="max-h-[calc(100dvh-2rem)] overflow-y-auto rounded-[var(--exec-cmdk-dialog-radius,12px)] bg-[var(--exec-cmdk-menu-bg,var(--surface))] [-webkit-backdrop-filter:var(--exec-cmdk-menu-blur,none)] [backdrop-filter:var(--exec-cmdk-menu-blur,none)] sm:max-w-xl [&_:is(input,textarea,select)]:bg-[var(--exec-well,var(--surface-raised))] [&_:is(input,textarea,select)]:outline-[var(--exec-border-hi,var(--line-strong))]"
	>
		<CaptureHeader
			{dialogHeading}
			{contextLabel}
			{type}
			disabled={draftLocked || !!files.length}
			onask={shellAi ? askTessToScope : undefined}
		/>

		<CaptureChoicesBanner {choicesState} {choicesMessage} onretry={() => void loadChoices()} />
		<!-- Cmd/Ctrl+Enter form shortcut handler -->
		<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
		<form
			class="flex flex-col gap-4"
			onsubmit={submit}
			onkeydown={handleFormKeydown}
			onpaste={(event) => attachmentField?.paste(event)}
			ondragover={(event) => attachmentField?.dragover(event)}
			ondrop={(event) => attachmentField?.drop(event)}
			novalidate
		>
			{#if allowTypeSwitch && !fixesTaskId}
				<CaptureTypePicker
					{uid}
					{type}
					disabled={draftLocked}
					onselect={(value) => {
						type = value;
						fieldErrors = {};
					}}
				/>
			{/if}

			<CaptureTitleField
				{uid}
				{type}
				disabled={draftLocked}
				error={fieldErrors.title}
				bind:ref={titleInput}
				bind:title
			/>

			<CaptureSimilarList
				{type}
				{similar}
				{addingId}
				busy={draftLocked || filesPending}
				onadd={addToExisting}
			/>

			{#if type === 'bug'}
				<CaptureBugFields
					{uid}
					disabled={draftLocked}
					{checking}
					whatHappenedError={fieldErrors.whatHappened}
					bind:whatHappened
					bind:expected
					bind:steps
					bind:environment
					bind:severity
					bind:whatHappenedInput
				/>
			{:else}
				<CaptureDescriptionField
					bind:this={descField}
					{uid}
					{type}
					employees={choices?.employees ?? []}
					disabled={draftLocked}
					bind:description
					bind:mentionedIds
					bind:assigneeId
				/>
			{/if}

			<AttachmentField
				bind:this={attachmentField}
				bind:items={files}
				{organizationId}
				maxItems={TASK_ATTACHMENTS_MAX}
				disabled={draftLocked}
				retainPreviewsOnUnmount
			/>

			<CaptureChecklistField
				bind:this={checklistField}
				{uid}
				disabled={draftLocked}
				{busy}
				bind:draftSteps
				bind:stepInput
			/>

			<CaptureScopeFields
				{uid}
				{choices}
				{choicesUnavailable}
				disabled={draftLocked}
				{selectedProject}
				{effectiveTeamName}
				teamError={fieldErrors.team}
				bind:chosenProjectId
				bind:chosenTeamId
				bind:priority
				bind:assignedTeamId
				bind:assigneeId
				bind:teamSelect
			/>

			<CaptureFooter
				{type}
				busy={busy || !!addingId}
				{checking}
				{unknownOpId}
				replayCreate={!!addAttempt || (unconfirmedCreate?.replay ?? false)}
				{choicesUnavailable}
				bugSubmitDisabledReason={filesPending
					? 'Finish uploading or remove failed attachments.'
					: bugSubmitDisabledReason}
				{submitLabel}
				tessRoutingLabel={tessRouting?.label}
				{formError}
				showSendToTess={Boolean(notifications) && !files.length}
				bind:createMore
				oncancel={() => handleOpenChange(false)}
				ondiscard={discardAttempt}
				oncheckstatus={checkSaveStatus}
				onsendtotess={() => void sendToTessAsync()}
			/>
		</form>
	</DialogContent>
</Dialog>

<ConfirmDialog
	bind:open={discardOpen}
	title={type === 'bug'
		? 'Discard this bug report?'
		: type === 'request'
			? 'Discard this unsaved request?'
			: 'Discard this unsaved task?'}
	description="Your unsaved text and attachments will be discarded."
	confirmLabel="Discard"
	busyLabel="Discarding…"
	destructive
	onconfirm={discardAttempt}
/>
