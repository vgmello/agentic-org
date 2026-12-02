import type { StagedAttachment } from '$lib/components/attachments/model';
import { asRec, asStr } from '$lib/platform/http/decode';
import { toAppError } from '$lib/proto';
import { OUTCOME_UNKNOWN } from '../budget';

export function taskWriteFailure(
	cause: unknown,
	sentIds: readonly string[] | undefined,
	files: readonly StagedAttachment[]
) {
	const error = toAppError(cause);
	const raw = asRec(cause);
	const uploadId = asStr(raw?.unavailableAttachmentId);
	const ambiguous = error.code === 'unavailable' || error.code === 'timeout';
	const recoverable =
		error.source === 'api' &&
		error.code === 'not_found' &&
		uploadId &&
		sentIds?.includes(uploadId) &&
		files.some((file) => file.uploadId === uploadId);
	return {
		ambiguous,
		uncertain: ambiguous || raw?.code === OUTCOME_UNKNOWN,
		field: asStr(raw?.field),
		message: recoverable
			? 'Retry or remove the unavailable attachment before saving.'
			: error.message,
		files: recoverable
			? files.map((file): StagedAttachment =>
					file.uploadId === uploadId
						? {
								...file,
								status: 'error',
								uploadId: undefined,
								uploaded: undefined,
								error: 'Attachment unavailable.'
							}
						: file
				)
			: undefined
	};
}
