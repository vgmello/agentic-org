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
	import { stagedUploadIds } from '$lib/components/attachments/model';
	import ConfirmDialog from '$lib/components/ConfirmDialog.svelte';
	import { workItemsApi } from '../../api';
	import { withDraftIdeationMarker } from '../../ideation';
	import { TYPE_WORD, taskHref } from '../../present';
	import type { TaskRow, TaskType } from '../../types';
	import { CaptureDraft, type CapturePayload } from './capture-draft.svelte';
	import { reserveCaptureWrite, useWorkCaptureAttempts } from './queue-capture-context';
	import { assessTessIntakeRouting, buildTessDraftPrompt } from './composer-helpers';
	import {
		buildExistingComment,
		captureDiscardHeading,
		classifyChoicesError,
		formatCaptureHeading,
		formatCaptureSubmitLabel,
		formatCreatedToast,
		getBugSubmitDisabledReason,
		persistDraftSteps,
		runTessIntakeBackground,
		scheduleSimilarSearch,
		validateCaptureDraft
	} from './capture-helpers';
	import CaptureBugFields from './CaptureBugFields.svelte';
	import CaptureChecklistField from './CaptureChecklistField.svelte';
	import CaptureChecklistRecovery from './CaptureChecklistRecovery.svelte';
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
		parkInQueue = false,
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
		parkInQueue?: boolean;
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

	const captureAttempts = useWorkCaptureAttempts();
	const captureKey = $derived(
		fixesTaskId ? `fix:${fixesTaskId}` : parkInQueue ? projectId : undefined
	);
	let draft = $state.raw(new CaptureDraft());
	let stopSaved: (() => void) | undefined;
	const {
		type,
		title,
		description,
		whatHappened,
		expected,
		steps,
		chosenProjectId,
		chosenTeamId,
		draftSteps,
		files,
		choices,
		choicesState,
		choicesMessage,
		busy,
		checking,
		addingId,
		unconfirmedCreate,
		addAttempt,
		fieldErrors,
		formError
	} = $derived(draft);
	let attachmentField = $state<ReturnType<typeof AttachmentField>>();
	const attachmentIds = $derived(stagedUploadIds(files));
	const filesPending = $derived(attachmentIds.length !== files.length);
	const choicesUnavailable = $derived(choicesState !== 'ready');
	let similar = $state.raw<TaskRow[]>([]);
	const unknownOpId = $derived(unconfirmedCreate?.payload.operationId ?? addAttempt?.operationId);
	const draftLocked = $derived(busy || !!addingId || checking || !!unknownOpId);
	let discardOpen = $state(false);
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
	const submitLabel = $derived(formatCaptureSubmitLabel(type, busy, Boolean(draft.assigneeId)));
	const selectedAssigneeName = $derived(
		choices?.employees.find((e) => e.id === draft.assigneeId)?.name
	);
	const tessRouting = $derived(
		type !== 'bug' && title.trim()
			? assessTessIntakeRouting(title, description, draftSteps, selectedAssigneeName)
			: null
	);

	async function loadChoices() {
		const owner = draft;
		const orgId = organizationId;
		const generation = appSession.sessionGeneration;
		const stillOpen = () => draft === owner && inCaptureScope(orgId, generation);
		owner.choicesState = 'loading';
		owner.choicesMessage = '';
		try {
			const loaded = await workItemsApi.choices(orgId);
			if (!stillOpen()) return;
			owner.choices = loaded;
			owner.choicesState = 'ready';
			if (projectId && loaded.projects.some((p) => p.id === projectId)) {
				owner.chosenProjectId = projectId;
			} else if (!chosenProjectId && !chosenTeamId && loaded.teams.length === 1) {
				owner.chosenTeamId = loaded.teams[0].id;
			}
		} catch (e) {
			if (!stillOpen()) return;
			const classified = classifyChoicesError(e);
			owner.choices = null;
			owner.choicesState = classified.state;
			owner.choicesMessage = classified.message;
		}
	}

	const stopSessionEnd = appSession.onSessionEnded(() => {
		if (captureKey === undefined) return;
		stopSaved?.();
		clearAttachments();
		draft = new CaptureDraft();
		discardOpen = false;
		open = false;
	});
	onDestroy(() => {
		stopSessionEnd();
		stopSaved?.();
		mounted = false;
		if (captureKey === undefined || !captureAttempts?.contains(draft)) draft.clearFiles();
	});

	const inCaptureScope = (orgId: string, generation = appSession.sessionGeneration) =>
		mounted &&
		generation === appSession.sessionGeneration &&
		organizationId === orgId &&
		(getActiveOrgId?.() ?? shellData?.organizationId ?? orgId) === orgId;

	function beginWrite() {
		const owner = draft;
		const orgId = organizationId;
		const generation = appSession.sessionGeneration;
		const key = captureKey;
		const attached = () =>
			open && draft === owner && captureKey === key && inCaptureScope(orgId, generation);
		return reserveCaptureWrite(owner, orgId, key, attached, captureAttempts);
	}

	function clearAttachments() {
		attachmentField?.clear();
		draft.clearFiles();
	}

	function resetDraftFields(preserveScope = false) {
		clearAttachments();
		draft.reset(preserveScope, projectId);
		descField?.resetMentions();
		checklistField?.resetError();
		similar = [];
		draft.fieldErrors = {};
		draft.formError = undefined;
	}

	function resetOnOpen(event: Event) {
		stopSaved?.();
		if (captureKey !== undefined) {
			const orgId = organizationId;
			const generation = appSession.sessionGeneration;
			const parked = captureAttempts?.get(orgId, captureKey);
			if (parked) {
				draft = parked;
				stopSaved = parked.observeSaved((message) => {
					if (!open || draft !== parked || !inCaptureScope(orgId, generation)) return;
					toast.success(message);
					open = false;
					void shellData?.refresh();
				});
				return;
			}
		} else if (unknownOpId || draft.checklistRecovery) return;
		draft.type = initialType;
		draft.createMore = false;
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
		if (isDirty && !unknownOpId && !draft.checklistRecovery) {
			open = true;
			discardOpen = true;
			return;
		}
		open = false;
	}

	async function discardAttempt() {
		if (busy || addingId || checking) return;
		discardOpen = false;
		if (captureKey !== undefined) captureAttempts?.release(organizationId, captureKey, draft);
		draft.discardAttempt();
		clearAttachments();
		open = false;
	}

	async function focusField(field: string) {
		await tick();
		if (field === 'title') titleInput?.focus();
		else if (field === 'whatHappened') whatHappenedInput?.focus();
		else if (field === 'team') teamSelect?.focus();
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
		draft.fieldErrors = {};
		draft.formError = undefined;
		const nextErrors = validateCaptureDraft({ type, title, whatHappened, effectiveTeamId });
		if (Object.keys(nextErrors).length > 0) {
			draft.fieldErrors = nextErrors;
			await focusField(Object.keys(nextErrors)[0]);
			return;
		}
		const routing = assessTessIntakeRouting(title, description, draftSteps, selectedAssigneeName);
		const capturedTitle = title.trim();
		const capturedType = type;
		const stepsToAttach = draft.checklistInput;
		const op = draft.operationId || newId();
		const basePayload = draft.payload(op, effectiveTeamId, fixesTaskId, relatesToTaskId);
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

		if (draft.createMore) {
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
	async function submit(event?: Event, retry?: CapturePayload) {
		event?.preventDefault();
		if (busy || addingId || checking) return;
		if (!retry && (unknownOpId || choicesUnavailable || filesPending)) return;
		draft.fieldErrors = {};
		draft.formError = undefined;

		const nextErrors = retry
			? {}
			: validateCaptureDraft({ type, title, whatHappened, effectiveTeamId });
		if (Object.keys(nextErrors).length > 0) {
			draft.fieldErrors = nextErrors;
			await focusField(Object.keys(nextErrors)[0]);
			return;
		}

		const write = beginWrite();
		if (!write) return;
		const { owner, orgId, current, attached } = write;
		const stepsToAttach = owner.checklistInput;
		const payload =
			retry ??
			owner.payload(owner.operationId || newId(), effectiveTeamId, fixesTaskId, relatesToTaskId);
		owner.operationId = payload.operationId;
		owner.busy = true;
		try {
			const created = await workItemsApi.create(orgId, payload);
			if (!current()) return;
			owner.unconfirmedCreate = undefined;
			const remainder = await persistDraftSteps(orgId, created.id, stepsToAttach, attached);
			if (!current() || (remainder && write.preserveChecklist(created.ref, remainder))) return;
			const message = formatCreatedToast(owner.type, created.ref, owner.choices, owner.assigneeId);
			if (!write.saved(message)) return;
			toast.success(message);
			oncreated?.({ ...created, type });
			if (draft.createMore) {
				resetDraftFields(true);
				void tick().then(() => titleInput?.focus());
			} else {
				clearAttachments();
				open = false;
			}
		} catch (e) {
			if (current()) {
				const field = owner.createFailed(e, payload);
				if (field && attached()) await focusField(field);
			}
		} finally {
			owner.busy = false;
		}
	}

	async function checkSaveStatus() {
		if (addAttempt) return addToExisting();
		const attempt = unconfirmedCreate;
		if (!attempt || busy || checking) return;
		if (attempt.replay) return submit(undefined, attempt.payload);
		const write = beginWrite();
		if (!write) return;
		const { owner, orgId, current } = write;
		owner.checking = true;
		try {
			const res = await workItemsApi.createOperation(orgId, attempt.payload.operationId);
			if (!current()) return;
			if (res.state === 'applied') {
				owner.unconfirmedCreate = undefined;
				if (write.preserveChecklist(res.ref, { steps: owner.checklistInput })) return;
				const message = `${TYPE_WORD[owner.type]} ${res.ref} saved.`;
				if (!write.saved(message)) return;
				open = false;
				toast.success(message);
				oncreated?.({ id: res.id, ref: res.ref, type });
			} else if (res.state === 'not_applied') {
				owner.unconfirmedCreate = undefined;
				owner.formError = res.reason;
			} else {
				owner.formError = 'Still waiting for confirmation from the office. Try Check status again.';
			}
		} catch (e) {
			if (current()) owner.formError = toAppError(e).message;
		} finally {
			owner.checking = false;
		}
	}

	async function addToExisting(row?: TaskRow) {
		if (busy || addingId || checking || unconfirmedCreate || filesPending) return;
		if (attachmentIds.length > TASK_COMMENT_ATTACHMENTS_MAX) {
			draft.formError = `A comment can include up to ${TASK_COMMENT_ATTACHMENTS_MAX} attachments.`;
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
		const write = beginWrite();
		if (!write) return;
		const { owner, orgId, current } = write;
		const { taskId, ...change } = attempt;
		owner.addingId = taskId;
		owner.formError = undefined;
		try {
			const res = await workItemsApi.addToExisting(orgId, taskId, change);
			if (!current()) return;
			owner.addAttempt = undefined;
			const message = `Added as a shared comment on ${res.ref}.`;
			if (!write.saved(message)) return;
			clearAttachments();
			open = false;
			toast.success(message);
			onadded?.(res.ref);
			await goto(resolve(taskHref(res.ref) as '/'));
		} catch (e) {
			if (!current()) return;
			owner.addFailed(e, attempt);
		} finally {
			owner.addingId = null;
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
		{#if draft.checklistRecovery}
			<CaptureChecklistRecovery
				{...draft.checklistRecovery}
				onedit={(text) => draft.editRejectedChecklistStep(text)}
				onclose={() => (open = false)}
				ondiscard={() => (discardOpen = true)}
			/>
		{:else}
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
							draft.type = value;
							draft.fieldErrors = {};
						}}
					/>
				{/if}

				<CaptureTitleField
					{uid}
					{type}
					disabled={draftLocked}
					error={fieldErrors.title}
					bind:ref={titleInput}
					bind:title={draft.title}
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
						bind:whatHappened={draft.whatHappened}
						bind:expected={draft.expected}
						bind:steps={draft.steps}
						bind:environment={draft.environment}
						bind:severity={draft.severity}
						bind:whatHappenedInput
					/>
				{:else}
					<CaptureDescriptionField
						bind:this={descField}
						{uid}
						{type}
						employees={choices?.employees ?? []}
						disabled={draftLocked}
						bind:description={draft.description}
						bind:mentionedIds={draft.mentionedIds}
						bind:assigneeId={draft.assigneeId}
					/>
				{/if}

				{#key draft}
					{@const owner = draft}
					<AttachmentField
						bind:this={attachmentField}
						bind:items={owner.files}
						{organizationId}
						maxItems={TASK_ATTACHMENTS_MAX}
						disabled={draftLocked}
						retainPreviewsOnUnmount
					/>
				{/key}

				<CaptureChecklistField
					bind:this={checklistField}
					{uid}
					disabled={draftLocked}
					{busy}
					bind:draftSteps={draft.draftSteps}
					bind:stepInput={draft.stepInput}
				/>

				<CaptureScopeFields
					{uid}
					{choices}
					{choicesUnavailable}
					disabled={draftLocked}
					{selectedProject}
					{effectiveTeamName}
					teamError={fieldErrors.team}
					bind:chosenProjectId={draft.chosenProjectId}
					bind:chosenTeamId={draft.chosenTeamId}
					bind:priority={draft.priority}
					bind:assignedTeamId={draft.assignedTeamId}
					bind:assigneeId={draft.assigneeId}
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
					bind:createMore={draft.createMore}
					oncancel={() => handleOpenChange(false)}
					ondiscard={captureKey !== undefined ? () => (discardOpen = true) : discardAttempt}
					oncheckstatus={checkSaveStatus}
					onsendtotess={() => void sendToTessAsync()}
				/>
			</form>
		{/if}
	</DialogContent>
</Dialog>

<ConfirmDialog
	bind:open={discardOpen}
	title={captureDiscardHeading(type, !!unknownOpId, !!draft.checklistRecovery)}
	description={draft.checklistRecovery
		? 'The Work item will stay saved.'
		: 'Your unsaved text and attachments will be discarded.'}
	confirmLabel="Discard"
	busyLabel="Discarding…"
	destructive
	onconfirm={discardAttempt}
/>
