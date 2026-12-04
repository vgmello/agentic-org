import { CHAT_LIMITS, type AnnouncementReason } from '$lib/modules/messaging/types';

export function composerValidationError(input: {
	announcement: AnnouncementReason | '' | undefined;
	hasPendingUploads: boolean;
	hasFailedUploads: boolean;
	body: string;
	readyAttachmentCount: number;
}): { error?: string; empty?: boolean } {
	if (input.announcement === '') {
		return { error: 'Choose a reason for your announcement.' };
	}
	if (input.hasPendingUploads) {
		return { error: 'Wait for attachments to finish uploading before sending.' };
	}
	if (input.hasFailedUploads) {
		return { error: 'Retry or remove failed attachments before sending.' };
	}
	if (input.body === '' && input.readyAttachmentCount === 0) {
		return { empty: true };
	}
	if (new TextEncoder().encode(input.body).byteLength > CHAT_LIMITS.bodyMax) {
		return { error: 'That message is too long. Shorten it or attach it as a file.' };
	}
	return {};
}
