import { revokeStagedPreviews, type StagedAttachment } from '$lib/components/attachments/model';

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
