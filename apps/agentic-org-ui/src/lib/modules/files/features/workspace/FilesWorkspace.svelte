<script lang="ts">
	import { onDestroy, tick } from 'svelte';
	import ChevronDown from '@lucide/svelte/icons/chevron-down';
	import AttachmentField from '$lib/components/attachments/AttachmentField.svelte';
	import AttachmentGallery from '$lib/components/attachments/AttachmentGallery.svelte';
	import { artifactStatusLabel } from '$lib/components/attachments/model';
	import { selectClass, textareaClass } from '$lib/components/classes';
	import { returnFocus } from '$lib/components/focus';
	import Loaded from '$lib/components/Loaded.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { appSession } from '$lib/platform/auth/app-session.svelte';
	import type { ArtifactStatus, AttachmentView } from '$lib/platform/http/attachments';
	import { FilesSave, type FilesWriter } from './files-save.svelte';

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
		projectWriter?: FilesWriter;
		recheckProjectWriter?: (signal: AbortSignal) => Promise<FilesWriter | undefined>;
		checkingAccess?: boolean;
		readOnly?: boolean;
	} = $props();

	const uid = $props.id();
	const statuses: ArtifactStatus[] = ['draft', 'review', 'final', 'superseded', 'archived'];
	let field = $state<ReturnType<typeof AttachmentField>>();
	let titleInput = $state<HTMLInputElement | null>(null);
	let noticeText = $state<HTMLElement | null>(null);
	let pageStatus = $state('');
	let editOpener: HTMLElement | undefined;
	const save = new FilesSave({
		get organizationId() {
			return organizationId;
		},
		get projectId() {
			return projectId;
		},
		get projectWriter() {
			return projectWriter;
		},
		get recheckProjectWriter() {
			return recheckProjectWriter;
		},
		get checkingAccess() {
			return checkingAccess;
		},
		get readOnly() {
			return readOnly;
		},
		get field() {
			return field;
		},
		async editFinished() {
			const opener = editOpener;
			editOpener = undefined;
			await tick();
			if (opener?.isConnected) opener.focus();
		}
	});
	const files = save.files;
	const available = $derived(appSession.hasSessionPair);

	onDestroy(() => save.dispose());

	export function focusDraft() {
		return returnFocus(titleInput);
	}

	// Discard removes the focused button; the unlocked title field takes focus once it renders.
	function discard() {
		void save.discardHeld();
		void tick().then(() => titleInput?.focus());
	}

	async function edit(file: AttachmentView, opener: HTMLElement) {
		if (!save.edit(file)) return;
		editOpener = opener;
		await tick();
		titleInput?.focus();
	}

	// The pressed control is disabled while the request runs; once it settles, focus returns to it or a usable neighbour.
	async function submit(event: SubmitEvent) {
		event.preventDefault();
		const opener = (event.submitter ?? document.activeElement) as HTMLElement | null;
		pageStatus = '';
		await save.submit();
		await returnFocus(opener, { fallback: () => noticeText ?? titleInput });
	}

	async function changePage(button: HTMLElement, cursor?: string) {
		await save.changePage(cursor);
		pageStatus = `Page ${save.cursors.length + 1} of files`;
		await returnFocus(button, {
			fallback: () => button.parentElement?.querySelector('button:not([disabled])') ?? null
		});
	}
</script>

{#if appSession.state.kind === 'loading'}
	<SkeletonRows label="files" />
{:else if !available}
	<p class="text-sm/6 text-fg-muted">Sign in to access files.</p>
{:else}
	<div class="flex min-w-0 flex-col gap-6" data-testid="files-workspace">
		{#if save.editing ? save.canEdit(save.editing) : save.canAdd}
			<form
				class="flex max-w-xl flex-col gap-3 rounded-xl bg-surface-raised p-4 outline-1 -outline-offset-1 outline-line"
				onsubmit={submit}
				onpaste={(event) => field?.paste(event)}
				ondragover={(event) => field?.dragover(event)}
				ondrop={(event) => field?.drop(event)}
			>
				<h2 class="text-sm/6 font-semibold text-fg">
					{save.editing ? 'Edit file details' : 'Add a file'}
				</h2>
				{#if !save.editing}
					<AttachmentField
						bind:this={field}
						bind:items={save.staged}
						{organizationId}
						disabled={save.inputsLocked || checkingAccess}
						beforeUpload={recheckProjectWriter ? save.authorizeProjectWrite : undefined}
						maxItems={1}
						showVisionNote={false}
					/>
				{/if}
				<div>
					<label for="{uid}-title" class="text-sm/6 font-medium text-fg"
						>Title {save.editing ? '' : '(optional)'}</label
					>
					<Input
						id="{uid}-title"
						class="mt-1"
						bind:ref={titleInput}
						bind:value={save.title}
						maxlength={160}
						disabled={save.inputsLocked}
					/>
				</div>
				<div>
					<label for="{uid}-description" class="text-sm/6 font-medium text-fg">Description</label>
					<textarea
						id="{uid}-description"
						class="mt-1 disabled:opacity-50 {textareaClass}"
						rows={2}
						bind:value={save.description}
						maxlength={280}
						disabled={save.inputsLocked}></textarea>
				</div>
				<div>
					<label for="{uid}-status" class="text-sm/6 font-medium text-fg">Status</label>
					<div class="relative mt-1">
						<select
							id="{uid}-status"
							class="appearance-none pe-9 disabled:opacity-50 forced-colors:appearance-auto {selectClass}"
							bind:value={save.status}
							disabled={save.inputsLocked}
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
				{#if save.pendingRegistration}
					<p class="text-sm/6 text-fg-body">
						The file save could not be confirmed. Retry it, or discard it: if it was saved, it
						appears in the list once discarded.
					</p>
				{/if}
				{#if save.error}<p role="alert" class="text-sm/6 text-danger-text">{save.error}</p>{/if}
				<div class="flex flex-wrap gap-2">
					<Button type="submit" size="sm" disabled={!save.canSubmit}
						>{save.busy
							? 'Saving…'
							: save.pendingRegistration
								? 'Retry original save'
								: save.editing
									? 'Save changes'
									: 'Save file'}</Button
					>
					{#if save.editing}<Button
							type="button"
							size="sm"
							variant="outline"
							onclick={save.finishEdit}
							disabled={save.busy}>Cancel</Button
						>{/if}
					{#if save.pendingRegistration}<Button
							type="button"
							size="sm"
							variant="outline"
							onclick={discard}
							disabled={save.busy}>Discard</Button
						>{/if}
				</div>
			</form>
		{/if}

		{#if save.notice}<p
				bind:this={noticeText}
				role="status"
				tabindex="-1"
				class="text-sm/6 text-fg-body focus:outline-none"
			>
				{save.notice}
			</p>{/if}
		<p class="sr-only" role="status">{pageStatus}</p>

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
								{#if save.canEdit(file)}
									<Button
										type="button"
										size="sm"
										variant="outline"
										disabled={save.inputsLocked || checkingAccess || save.staged.length > 0}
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
		{#if save.cursors.length || files.data?.next_cursor}
			<nav class="flex gap-2" aria-label="File pages">
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={save.busy || files.reloading || !save.cursors.length}
					onclick={(event) => changePage(event.currentTarget)}>Previous</Button
				>
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={save.busy || files.reloading || !files.data?.next_cursor}
					onclick={(event) => changePage(event.currentTarget, files.data?.next_cursor)}>Next</Button
				>
			</nav>
		{/if}
	</div>
{/if}
