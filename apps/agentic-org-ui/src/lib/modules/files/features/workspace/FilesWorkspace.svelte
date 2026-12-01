<script lang="ts">
	import { onDestroy, tick } from 'svelte';
	import ChevronDown from '@lucide/svelte/icons/chevron-down';
	import AttachmentField from '$lib/components/attachments/AttachmentField.svelte';
	import AttachmentGallery from '$lib/components/attachments/AttachmentGallery.svelte';
	import { artifactStatusLabel, type StagedAttachment } from '$lib/components/attachments/model';
	import { selectClass, textareaClass } from '$lib/components/classes';
	import { returnFocus } from '$lib/components/focus';
	import Loaded from '$lib/components/Loaded.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import { Resource } from '$lib/components/resource.svelte';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import {
		listFiles,
		registerFile,
		updateFile,
		type ArtifactStatus,
		type AttachmentView,
		type RegisterFileInput,
		type UpdateFileInput
	} from '$lib/platform/http/attachments';
	import { NotDispatchedError } from '$lib/platform/http/errors';
	import { toAppError } from '$lib/proto';

	type Writer = { employeeId: string; owner: boolean };
	type FileSave =
		| { file: AttachmentView; input: UpdateFileInput }
		| { file?: undefined; input: RegisterFileInput };

	let {
		organizationId,
		projectId,
		projectWriter,
		recheckProjectWriter,
		checkingAccess = false,
		readOnly = false
	}: {
		organizationId: string;
		projectId?: string;
		projectWriter?: Writer;
		recheckProjectWriter?: (signal: AbortSignal) => Promise<Writer | undefined>;
		checkingAccess?: boolean;
		readOnly?: boolean;
	} = $props();

	const uid = $props.id();
	const statuses: ArtifactStatus[] = ['draft', 'review', 'final', 'superseded', 'archived'];
	const target = $derived(
		projectId === undefined
			? ({ scope: 'user_private', target_kind: 'user_private' } as const)
			: ({ scope: 'shared', target_kind: 'project', target_id: projectId } as const)
	);
	let cursors = $state<string[]>([]);
	let field = $state<ReturnType<typeof AttachmentField>>();
	let staged = $state.raw<StagedAttachment[]>([]);
	let editing = $state.raw<AttachmentView>();
	let title = $state('');
	let titleInput = $state<HTMLInputElement | null>(null);
	let description = $state('');
	let status = $state<ArtifactStatus>('final');
	let busy = $state(false);
	let pendingRegistration = $state.raw<RegisterFileInput>();
	const inputsLocked = $derived(busy || !!pendingRegistration);
	let error = $state('');
	let notice = $state('');
	let attempt: { key: string; commandId: string } | undefined;
	let editOpener: HTMLElement | undefined;
	let mutation: AbortController | undefined;
	const uploadId = $derived(staged[0]?.status === 'ready' ? staged[0].uploadId : undefined);
	const available = $derived(appSession.hasSessionPair);
	const canAdd = $derived(!readOnly && (projectId === undefined || projectWriter !== undefined));
	const canSubmit = $derived(
		available &&
			!busy &&
			!checkingAccess &&
			(editing ? canEdit(editing) : canAdd && Boolean(pendingRegistration || uploadId))
	);

	function canWriteFile(writer: Writer | undefined, file: AttachmentView) {
		return !!writer && (writer.owner || writer.employeeId === file.uploaded_by_employee_id);
	}

	function canEdit(file: AttachmentView) {
		return canAdd && (projectId === undefined || canWriteFile(projectWriter, file));
	}

	async function authorizeProjectWrite(signal: AbortSignal, file?: AttachmentView) {
		const writer = await recheckProjectWriter?.(signal);
		signal.throwIfAborted();
		if (!writer || (file && !canWriteFile(writer, file))) {
			throw new Error('You no longer have permission to change these project files.');
		}
	}

	const files = new Resource(async (signal) => {
		if (appSession.state.kind === 'loading') await appSession.boot();
		if (signal?.aborted || !appSession.hasSessionPair) return { attachments: [] };
		const result = await listFiles(
			organizationId,
			{ ...target, limit: 24, cursor: cursors.at(-1) },
			signal
		);
		const matching = result.attachments.filter(
			(file) =>
				file.scope === target.scope &&
				file.target_kind === target.target_kind &&
				(projectId === undefined || file.target_id === projectId)
		);
		return {
			...result,
			attachments: [...new Map(matching.map((file) => [file.id, file])).values()]
		};
	});

	onDestroy(() => mutation?.abort());

	export function focusDraft() {
		return returnFocus(titleInput);
	}

	function reset() {
		editing = undefined;
		attempt = undefined;
		pendingRegistration = undefined;
		title = '';
		description = '';
		status = 'final';
		error = '';
	}

	async function edit(file: AttachmentView, opener: HTMLElement) {
		if (inputsLocked || checkingAccess || !canEdit(file)) return;
		editOpener = opener;
		editing = file;
		title = file.title;
		description = file.description ?? '';
		status = file.artifact_status;
		error = '';
		notice = '';
		attempt = undefined;
		await tick();
		titleInput?.focus();
	}

	async function finishEdit() {
		const opener = editOpener;
		editOpener = undefined;
		reset();
		await tick();
		if (opener?.isConnected) opener.focus();
	}

	async function changePage(cursor?: string) {
		cursors = cursor ? [...cursors, cursor] : cursors.slice(0, -1);
		await files.reload();
	}

	function changedMetadata(file: AttachmentView): UpdateFileInput {
		return {
			...(title !== file.title ? { title: title.trim() } : {}),
			...(description !== (file.description ?? '') ? { description } : {}),
			...(status !== file.artifact_status ? { artifact_status: status } : {})
		};
	}

	async function reloadAfterSave(signal: AbortSignal) {
		await files.reload();
		if (signal.aborted) return false;
		busy = false;
		await finishEdit();
		return !signal.aborted;
	}

	async function reportSaveFailure(
		err: unknown,
		file: AttachmentView | undefined,
		registration: RegisterFileInput | undefined,
		signal: AbortSignal
	) {
		if (signal.aborted) return;
		const failure = toAppError(err);
		const unconfirmed =
			failure.source !== 'api' ||
			['timeout', 'unavailable', 'storage_error', 'unknown'].includes(failure.code);
		if (file?.scope === 'user_private' && unconfirmed) {
			if (await reloadAfterSave(signal)) {
				error =
					'Save could not be confirmed. Reopen the file to review its latest details before editing again.';
			}
			return;
		}
		const replay = pendingRegistration && registration === pendingRegistration;
		const httpStatus = err && typeof err === 'object' && 'status' in err ? err.status : undefined;
		if (
			replay &&
			failure.source === 'api' &&
			failure.code === 'not_found' &&
			failure.message === 'attachment not found' &&
			httpStatus === 404
		) {
			// The Office looks up an exact registration before reading the stage. A project
			// target can also be hidden, so its writer must still be confirmed.
			try {
				if (recheckProjectWriter) await authorizeProjectWrite(signal);
			} catch {
				if (!signal.aborted) error = failure.message;
				return;
			}
			if (signal.aborted) return;
			field?.clear();
			pendingRegistration = undefined;
			attempt = undefined;
			cursors = [];
			error = 'The uploaded file is no longer available. Choose the file again.';
			await files.reload();
			return;
		}
		if (
			replay &&
			failure.source === 'api' &&
			failure.code === 'invalid_request' &&
			(httpStatus === 400 || httpStatus === 422)
		) {
			pendingRegistration = undefined;
			attempt = undefined;
		}

		if (registration && unconfirmed && !(err instanceof NotDispatchedError)) {
			pendingRegistration = registration;
		}
		error = failure.message;
	}

	async function save(operation: FileSave) {
		const file = operation.file;
		const request = new AbortController();
		const { signal } = request;
		mutation = request;
		busy = true;
		error = '';
		notice = '';
		let registration: RegisterFileInput | undefined;
		try {
			if (recheckProjectWriter) await authorizeProjectWrite(signal, file);
			let saved: AttachmentView;
			if (operation.file) {
				saved = await updateFile(organizationId, operation.file.id, operation.input, signal);
			} else {
				registration = operation.input;
				saved = await registerFile(organizationId, registration, signal);
			}
			if (signal.aborted) return;
			field?.clear();
			if (!file) cursors = [];
			if (await reloadAfterSave(signal)) {
				notice = file ? 'File details saved.' : `Saved ${saved.title || saved.filename}.`;
			}
		} catch (err) {
			await reportSaveFailure(err, file, registration, signal);
		} finally {
			if (!signal.aborted) busy = false;
			if (mutation === request) mutation = undefined;
		}
	}

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (!canSubmit) return;
		if (pendingRegistration) return save({ input: pendingRegistration });
		const file = editing;
		const trimmedTitle = title.trim();
		if (file && !trimmedTitle) {
			error = 'Enter a title for this file.';
			return;
		}
		const metadata = file
			? changedMetadata(file)
			: {
					title: trimmedTitle || undefined,
					description: description || undefined,
					artifact_status: status
				};
		if (file && !Object.keys(metadata).length) {
			await finishEdit();
			return;
		}
		const key = JSON.stringify([file?.id, uploadId, target, metadata]);
		if (attempt?.key !== key) attempt = { key, commandId: appSession.newOperationId() };
		const input = { ...metadata, command_id: attempt.commandId };
		if (file) return save({ file, input });
		await save({
			input: {
				...input,
				target_kind: target.target_kind,
				target_id: projectId,
				upload_id: uploadId
			}
		});
	}
</script>

{#if appSession.state.kind === 'loading'}
	<SkeletonRows label="files" />
{:else if !available}
	<p class="text-sm/6 text-fg-muted">Sign in to access files.</p>
{:else}
	<div class="flex min-w-0 flex-col gap-6" data-testid="files-workspace">
		{#if editing ? canEdit(editing) : canAdd}
			<form
				class="flex max-w-xl flex-col gap-3 rounded-xl bg-surface-raised p-4 outline-1 -outline-offset-1 outline-line"
				onsubmit={submit}
				onpaste={(event) => field?.paste(event)}
				ondragover={(event) => field?.dragover(event)}
				ondrop={(event) => field?.drop(event)}
			>
				<h2 class="text-sm/6 font-semibold text-fg">
					{editing ? 'Edit file details' : 'Add a file'}
				</h2>
				{#if !editing}
					<AttachmentField
						bind:this={field}
						bind:items={staged}
						{organizationId}
						disabled={inputsLocked || checkingAccess}
						beforeUpload={recheckProjectWriter ? authorizeProjectWrite : undefined}
						maxItems={1}
						showVisionNote={false}
					/>
				{/if}
				<div>
					<label for="{uid}-title" class="text-sm/6 font-medium text-fg"
						>Title {editing ? '' : '(optional)'}</label
					>
					<Input
						id="{uid}-title"
						class="mt-1"
						bind:ref={titleInput}
						bind:value={title}
						maxlength={160}
						disabled={inputsLocked}
					/>
				</div>
				<div>
					<label for="{uid}-description" class="text-sm/6 font-medium text-fg">Description</label>
					<textarea
						id="{uid}-description"
						class="mt-1 disabled:opacity-50 {textareaClass}"
						rows={2}
						bind:value={description}
						maxlength={280}
						disabled={inputsLocked}></textarea>
				</div>
				<div>
					<label for="{uid}-status" class="text-sm/6 font-medium text-fg">Status</label>
					<div class="relative mt-1">
						<select
							id="{uid}-status"
							class="appearance-none pe-9 disabled:opacity-50 forced-colors:appearance-auto {selectClass}"
							bind:value={status}
							disabled={inputsLocked}
						>
							{#each statuses as option (option)}
								<option value={option}>{artifactStatusLabel(option)}</option>
							{/each}
						</select>
						<ChevronDown
							class="pointer-events-none absolute end-3 top-1/2 size-4 -translate-y-1/2 text-fg-muted forced-colors:hidden"
							aria-hidden="true"
						/>
					</div>
				</div>
				{#if pendingRegistration}
					<p class="text-sm/6 text-fg-body">The file save could not be confirmed.</p>
				{/if}
				{#if error}<p role="alert" class="text-sm/6 text-danger-text">{error}</p>{/if}
				<div class="flex flex-wrap gap-2">
					<Button type="submit" size="sm" disabled={!canSubmit}
						>{busy
							? 'Saving…'
							: pendingRegistration
								? 'Retry original save'
								: editing
									? 'Save changes'
									: 'Save file'}</Button
					>
					{#if editing}<Button
							type="button"
							size="sm"
							variant="outline"
							onclick={finishEdit}
							disabled={busy}>Cancel</Button
						>{/if}
				</div>
			</form>
		{/if}

		{#if notice}<p role="status" class="text-sm/6 text-fg-body">{notice}</p>{/if}

		<Loaded
			resource={files}
			label="files"
			error="Couldn't load files"
			isEmpty={(page) => page.attachments.length === 0}
			emptyTitle="No files here yet"
			emptyLevel={2}
		>
			{#snippet children(page)}
				<ul class="flex flex-col gap-3" aria-label="Saved files">
					{#each page.attachments as file (file.id)}
						<li
							class="flex min-w-0 flex-col gap-2 rounded-xl bg-surface-raised p-4 outline-1 -outline-offset-1 outline-line"
						>
							<div class="flex flex-wrap items-center justify-between gap-2">
								<h3 class="min-w-0 text-sm/6 font-semibold text-fg [overflow-wrap:anywhere]">
									{file.title || file.filename}
								</h3>
								{#if canEdit(file)}
									<Button
										type="button"
										size="sm"
										variant="outline"
										disabled={inputsLocked || checkingAccess || staged.length > 0}
										aria-label="Edit details for {file.title || file.filename}"
										onclick={(event) => edit(file, event.currentTarget)}>Edit details</Button
									>
								{/if}
							</div>
							{#if file.description}<p
									class="text-sm/6 text-fg-secondary whitespace-pre-wrap [overflow-wrap:anywhere]"
								>
									{file.description}
								</p>{/if}
							<AttachmentGallery attachments={[file]} {organizationId} compact lazy />
						</li>
					{/each}
				</ul>
			{/snippet}
		</Loaded>
		{#if cursors.length || files.data?.next_cursor}
			<div class="flex gap-2" aria-label="File pages">
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={busy || files.reloading || !cursors.length}
					onclick={() => changePage()}>Previous</Button
				>
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={busy || files.reloading || !files.data?.next_cursor}
					onclick={() => changePage(files.data?.next_cursor)}>Next</Button
				>
			</div>
		{/if}
	</div>
{/if}
