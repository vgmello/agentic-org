// Saving in the Files workspace: the paged list, the add and edit form state, command_id reuse, the held
// registration behind "Retry original save" and recovery after a failed save. The component keeps markup,
// bindings and focus.
import type { StagedAttachment } from '$lib/components/attachments/model';
import { Resource } from '$lib/components/resource.svelte';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { drafts } from '$lib/platform/auth/draft-registry';
import {
	listFiles,
	registerFile,
	updateFile,
	type ArtifactStatus,
	type AttachmentView,
	type ListFilesResult,
	type RegisterFileInput,
	type UpdateFileInput
} from '$lib/platform/http/attachments';
import { toAppError } from '$lib/proto';
import { isUnconfirmedSave, settleRegistrationFailure } from './save-failure';

export type FilesWriter = { employeeId: string; owner: boolean };
type FileSave =
	{ file: AttachmentView; input: UpdateFileInput } | { file?: undefined; input: RegisterFileInput };

/** The workspace props and view parts a save reaches, read live. */
export interface FilesSaveView {
	readonly organizationId: string;
	readonly projectId?: string;
	readonly projectWriter?: FilesWriter;
	readonly recheckProjectWriter?: (signal: AbortSignal) => Promise<FilesWriter | undefined>;
	readonly checkingAccess: boolean;
	readonly readOnly: boolean;
	readonly field: { clear(): void } | undefined;
	/** Runs once an edit's form is reset: gives focus back to whatever opened the edit. */
	editFinished(): Promise<void>;
}

function canWriteFile(writer: FilesWriter | undefined, file: AttachmentView) {
	return !!writer && (writer.owner || writer.employeeId === file.uploaded_by_employee_id);
}

/** The last answer for each file ID, at the ID's first position. */
function onePerId(files: AttachmentView[]) {
	return [...new Map(files.map((file) => [file.id, file])).values()];
}

export class FilesSave {
	cursors = $state<string[]>([]);
	staged = $state.raw<StagedAttachment[]>([]);
	editing = $state.raw<AttachmentView>();
	title = $state('');
	description = $state('');
	status = $state<ArtifactStatus>('final');
	busy = $state(false);
	pendingRegistration = $state.raw<RegisterFileInput>();
	error = $state('');
	notice = $state('');
	readonly files: Resource<ListFilesResult>;
	#view: FilesSaveView;
	#attempt: { key: string; commandId: string } | undefined;
	#mutation: AbortController | undefined;
	#stopSessionEnded: () => void;
	#stopDraft: () => void;
	readonly #uploadId = $derived(
		this.staged[0]?.status === 'ready' ? this.staged[0].uploadId : undefined
	);
	readonly #target = $derived.by(() =>
		this.#view.projectId === undefined
			? ({ scope: 'user_private', target_kind: 'user_private' } as const)
			: ({ scope: 'shared', target_kind: 'project', target_id: this.#view.projectId } as const)
	);
	readonly inputsLocked = $derived(this.busy || !!this.pendingRegistration);
	readonly canAdd = $derived.by(
		() =>
			!this.#view.readOnly &&
			(this.#view.projectId === undefined || this.#view.projectWriter !== undefined)
	);
	readonly canSubmit = $derived.by(
		() =>
			appSession.hasSessionPair &&
			!this.busy &&
			!this.#view.checkingAccess &&
			(this.editing
				? this.canEdit(this.editing)
				: this.canAdd && Boolean(this.pendingRegistration || this.#uploadId))
	);

	constructor(view: FilesSaveView) {
		this.#view = view;
		this.files = new Resource((signal) => this.#list(signal));
		this.#stopSessionEnded = appSession.onSessionEnded(() => this.dispose());
		// A held registration or unregistered upload is lost on navigation, so sign-out and account switch ask first.
		this.#stopDraft = drafts.registerRetained(() =>
			Boolean(this.pendingRegistration || this.#uploadId)
		);
	}

	/** Aborts the save in flight and the list read; the workspace is torn down or its session ended. */
	dispose() {
		this.#stopSessionEnded();
		this.#stopDraft();
		this.#mutation?.abort();
		this.files.dispose();
	}

	canEdit(file: AttachmentView) {
		const { projectId, projectWriter } = this.#view;
		return this.canAdd && (projectId === undefined || canWriteFile(projectWriter, file));
	}

	authorizeProjectWrite = async (signal: AbortSignal, file?: AttachmentView) => {
		const writer = await this.#view.recheckProjectWriter?.(signal);
		signal.throwIfAborted();
		if (!writer || (file && !canWriteFile(writer, file))) {
			throw new Error('You no longer have permission to change these project files.');
		}
	};

	async #list(signal?: AbortSignal): Promise<ListFilesResult> {
		if (appSession.state.kind === 'loading') await appSession.boot();
		if (signal?.aborted || !appSession.hasSessionPair) return { attachments: [] };
		const { organizationId, projectId } = this.#view;
		const target = this.#target;
		const result = await listFiles(
			organizationId,
			{ ...target, limit: 24, cursor: this.cursors.at(-1) },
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
			attachments: onePerId(matching)
		};
	}

	/** Opens `file` in the form; false when it can't be edited now. */
	edit(file: AttachmentView) {
		if (this.inputsLocked || this.#view.checkingAccess || !this.canEdit(file)) return false;
		this.editing = file;
		this.title = file.title;
		this.description = file.description ?? '';
		this.status = file.artifact_status;
		this.error = '';
		this.notice = '';
		this.#attempt = undefined;
		return true;
	}

	finishEdit = async () => {
		this.editing = undefined;
		this.#attempt = undefined;
		this.pendingRegistration = undefined;
		this.title = '';
		this.description = '';
		this.status = 'final';
		this.error = '';
		await this.#view.editFinished();
	};

	/** Drops the held registration and its upload; the reload shows it if the Office did apply it. */
	discardHeld = async () => {
		if (this.busy) return;
		this.#view.field?.clear();
		this.staged = [];
		this.cursors = [];
		this.pendingRegistration = undefined;
		this.#attempt = undefined;
		this.error = '';
		await this.files.reload();
	};

	async changePage(cursor?: string) {
		this.cursors = cursor ? [...this.cursors, cursor] : this.cursors.slice(0, -1);
		await this.files.reload();
	}

	#changedMetadata(file: AttachmentView): UpdateFileInput {
		return {
			...(this.title !== file.title ? { title: this.title.trim() } : {}),
			...(this.description !== (file.description ?? '') ? { description: this.description } : {}),
			...(this.status !== file.artifact_status ? { artifact_status: this.status } : {})
		};
	}

	async #reloadAfterSave(signal: AbortSignal) {
		await this.files.reload();
		if (signal.aborted) return false;
		this.busy = false;
		await this.finishEdit();
		return !signal.aborted;
	}

	async #reportSaveFailure(
		err: unknown,
		file: AttachmentView | undefined,
		registration: RegisterFileInput | undefined,
		signal: AbortSignal
	) {
		if (signal.aborted) return;
		const failure = toAppError(err);
		if (file?.scope === 'user_private' && isUnconfirmedSave(failure)) {
			if (await this.#reloadAfterSave(signal)) {
				this.error =
					'Save could not be confirmed. Reopen the file to review its latest details before editing again.';
			}
			return;
		}
		const outcome = settleRegistrationFailure(err, registration, this.pendingRegistration);
		if (outcome.kind === 'kept') {
			this.pendingRegistration = outcome.pending;
			this.error = failure.message;
			return;
		}
		let message = failure.message;
		let missingUpload = false;
		if (outcome.missing) {
			// A 404 covers a missing upload and a hidden project target, so the writer must still be confirmed.
			try {
				if (this.#view.recheckProjectWriter) await this.authorizeProjectWrite(signal);
				missingUpload = true;
				message = 'The uploaded file is no longer available. Choose the file again.';
			} catch (recheck) {
				message = toAppError(recheck).message;
			}
			if (signal.aborted) return;
		}
		if (missingUpload) {
			this.#view.field?.clear();
			this.cursors = [];
		}
		this.pendingRegistration = undefined;
		this.#attempt = undefined;
		this.error = message;
		if (outcome.missing) await this.files.reload();
	}

	async #save(operation: FileSave) {
		const file = operation.file;
		const request = new AbortController();
		const { signal } = request;
		this.#mutation = request;
		this.busy = true;
		this.error = '';
		this.notice = '';
		let registration: RegisterFileInput | undefined;
		try {
			if (this.#view.recheckProjectWriter) await this.authorizeProjectWrite(signal, file);
			const { organizationId } = this.#view;
			let saved: AttachmentView;
			if (operation.file) {
				saved = await updateFile(organizationId, operation.file.id, operation.input, signal);
			} else {
				registration = operation.input;
				saved = await registerFile(organizationId, registration, signal);
			}
			if (signal.aborted) return;
			this.#view.field?.clear();
			if (!file) this.cursors = [];
			if (await this.#reloadAfterSave(signal)) {
				this.notice = file ? 'File details saved.' : `Saved ${saved.title || saved.filename}.`;
			}
		} catch (err) {
			await this.#reportSaveFailure(err, file, registration, signal);
		} finally {
			if (!signal.aborted) this.busy = false;
			if (this.#mutation === request) this.#mutation = undefined;
		}
	}

	/** Saves the form, or replays the held registration with its original command_id. */
	async submit() {
		if (!this.canSubmit) return;
		if (this.pendingRegistration) return this.#save({ input: this.pendingRegistration });
		const file = this.editing;
		const trimmedTitle = this.title.trim();
		if (file && !trimmedTitle) {
			this.error = 'Enter a title for this file.';
			return;
		}
		const metadata = file
			? this.#changedMetadata(file)
			: {
					title: trimmedTitle || undefined,
					description: this.description || undefined,
					artifact_status: this.status
				};
		if (file && !Object.keys(metadata).length) {
			await this.finishEdit();
			return;
		}
		const target = this.#target;
		const key = JSON.stringify([file?.id, this.#uploadId, target, metadata]);
		if (this.#attempt?.key !== key) this.#attempt = { key, commandId: appSession.newOperationId() };
		const input = { ...metadata, command_id: this.#attempt.commandId };
		if (file) return this.#save({ file, input });
		await this.#save({
			input: {
				...input,
				target_kind: target.target_kind,
				target_id: this.#view.projectId,
				upload_id: this.#uploadId
			}
		});
	}
}
