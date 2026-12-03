// Project Files write access: who may change a project's shared files, re-checked whenever the organization feed
// says access may have changed and confirmed with HQ again before each save. Every answer is fenced by a revision,
// the scope it was asked for and the newest log position already confirmed, so a superseded, torn-down or
// out-of-order answer never changes what the Files workspace allows.
import { untrack } from 'svelte';
import type { Attachment } from 'svelte/attachments';
import { isAfter } from '$lib/modules/organization/live';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import type { ProjectFrameContext } from '$lib/platform/workspace/project-frame';
import { toAppError, type Position } from '$lib/proto';
import { projectsApi, watchProjectFilesAccess } from '../../api';
import type { ProjectDetail, ProjectFileAccess } from '../../types';

type ProjectFilesWriter = ProjectDetail['viewer']['files'];

/** The part of the mounted Files workspace that takes focus back after a retry. */
interface FilesDraftFocus {
	focusDraft(): unknown;
}

type Confirmed = { writer: ProjectFilesWriter; position?: ProjectFileAccess['position'] };

export class ProjectFilesAccess {
	readonly #frame: ProjectFrameContext<ProjectDetail>;
	#access = $state.raw<{ scope: string; writer: ProjectFilesWriter }>();
	#checking = $state<string>();
	#unavailable = $state<string>();
	#revision = 0;
	#latestAuthorization: { scope: string; position: Position } | undefined;
	#retry: ((from: HTMLElement) => void) | undefined;
	readonly projectId = $derived.by(() => this.#frame.project.id);
	#scope = $derived.by(() =>
		JSON.stringify([this.#frame.organizationId, this.projectId, appSession.sessionGeneration])
	);
	/** The writer the workspace may act as: this scope's last confirmed answer, else the frame's current one. */
	readonly projectWriter = $derived.by((): ProjectFilesWriter => {
		if (this.#access?.scope === this.#scope) return this.#access.writer;
		const frameWriter = this.#frame.project.viewer.files;
		return frameWriter?.sessionGeneration === appSession.sessionGeneration
			? frameWriter
			: undefined;
	});
	/** Changes with the scope or the writer, so the workspace starts over (`{#key}`). */
	readonly writeScope = $derived(
		JSON.stringify([this.#scope, this.projectWriter?.employeeId, this.projectWriter?.owner])
	);
	/** A check for this scope is in flight. */
	readonly checking = $derived(this.#checking === this.#scope);
	/** The last check for this scope was inconclusive, so file changes pause until a retry. */
	readonly unavailable = $derived(this.#unavailable === this.#scope);
	/** The mounted Files workspace (`bind:this`); focused again when a retry reconfirms the same writer. */
	workspace = $state<FilesDraftFocus>();

	constructor(frame: ProjectFrameContext<ProjectDetail>) {
		this.#frame = frame;
	}

	/**
	 * The section's `{@attach}`: watches access while a session pair exists. It reads the scope, so a new
	 * organization, project or session generation tears the old watch down and starts another.
	 */
	get observer(): Attachment | undefined {
		if (!appSession.hasSessionPair) return;
		return this.#observe(this.#scope, this.#frame.organizationId, this.projectId);
	}

	/** Retry an inconclusive check; `from` gets focus handed on when the same writer is confirmed. */
	retry(from: HTMLElement) {
		if (!this.checking) this.#retry?.(from);
	}

	/** Pre-save check (FilesWorkspace `recheckProjectWriter`): the writer HQ confirms now, or a rejection. */
	verifyProjectWriter = async (signal: AbortSignal): Promise<ProjectFilesWriter> => {
		if (!appSession.hasSessionPair) return;
		const result = this.checking
			? undefined
			: await this.#read(
					this.#scope,
					this.#frame.organizationId,
					this.projectId,
					signal,
					'preflight'
				);
		signal.throwIfAborted();
		if (!result) throw new Error('Project file access could not be checked.');
		return result.writer;
	};

	#noteAuthorization(requestedScope: string, position: Position) {
		const latest = this.#latestAuthorization;
		if (latest?.scope !== requestedScope || isAfter(position, latest.position)) {
			this.#latestAuthorization = { scope: requestedScope, position };
		}
	}

	async #read(
		requestedScope: string,
		organizationId: string,
		projectId: string,
		signal: AbortSignal,
		purpose: 'watch' | 'preflight',
		onConfirmed?: (writer: ProjectFilesWriter) => void
	): Promise<Confirmed | undefined> {
		const requestRevision = this.#revision;
		let result: ProjectFileAccess | undefined;
		let inconclusive = false;
		try {
			result = await projectsApi.fileAccess(organizationId, projectId, signal);
		} catch (err) {
			// Only HQ's own refusal is an answer (no write access); anything else leaves access unknown.
			const failure = toAppError(err);
			inconclusive =
				failure.source !== 'api' ||
				(failure.code !== 'not_authorized' && failure.code !== 'not_found');
		}
		if (signal.aborted || requestRevision !== this.#revision || requestedScope !== this.#scope)
			return;
		if (inconclusive) {
			this.#unavailable = requestedScope;
			return;
		}
		if (result) {
			const latest = this.#latestAuthorization;
			const olderAuthorization =
				latest?.scope === requestedScope && isAfter(latest.position, result.position);
			if (olderAuthorization || !this.#frame.confirmArchiveStatus(result)) {
				if (purpose === 'preflight') this.#unavailable = requestedScope;
				return;
			}
			this.#noteAuthorization(requestedScope, result.position);
		}
		const writer =
			!this.#frame.project.archived &&
			result?.writer?.sessionGeneration === appSession.sessionGeneration
				? result.writer
				: undefined;
		onConfirmed?.(writer);
		this.#unavailable = undefined;
		this.#access = { scope: requestedScope, writer };
		return { writer, position: result?.position };
	}

	#observe(requestedScope: string, organizationId: string, projectId: string): Attachment {
		return () => {
			let pending: AbortController | undefined;
			let stop: (() => void) | undefined;
			let seeded = false;
			let disposed = false;
			const refresh = (from?: HTMLElement, position?: Position) => {
				if (disposed || requestedScope !== this.#scope) return;
				if (position) this.#noteAuthorization(requestedScope, position);
				pending?.abort();
				const request = new AbortController();
				pending = request;
				this.#revision += 1;
				this.#checking = requestedScope;
				let focusWorkspace: FilesDraftFocus | undefined;
				void this.#read(
					requestedScope,
					organizationId,
					projectId,
					request.signal,
					'watch',
					(writer) => {
						const current = this.projectWriter;
						if (
							from &&
							document.activeElement === from &&
							writer &&
							writer.employeeId === current?.employeeId &&
							writer.owner === current?.owner
						) {
							focusWorkspace = this.workspace;
						}
					}
				).then((result) => {
					if (pending !== request || request.signal.aborted || requestedScope !== this.#scope)
						return;
					pending = undefined;
					this.#checking = undefined;
					// Watch from the first confirmed position; until one is known, re-subscribe once it is.
					if (!stop || (!seeded && result?.position)) {
						stop?.();
						seeded = !!result?.position;
						stop = watchProjectFilesAccess(organizationId, result?.position, (position) =>
							refresh(undefined, position)
						);
					}
					if (focusWorkspace === this.workspace) void focusWorkspace?.focusDraft();
				});
			};
			this.#retry = refresh;
			// The attachment runs in an effect; only the scope (read by `observer`) may restart the watch.
			untrack(() => refresh());
			return () => {
				disposed = true;
				stop?.();
				pending?.abort();
				if (this.#retry === refresh) this.#retry = undefined;
				if (this.#checking === requestedScope) this.#checking = undefined;
			};
		};
	}
}
