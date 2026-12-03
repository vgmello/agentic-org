// What a failed file save means for the registration the Files workspace holds for "Retry original save".
// Decided on the error's source, code and HTTP status only: the Office sends the same "attachment not found"
// text for a missing upload and for a policy refusal, so message text tells the UI nothing.
import type { RegisterFileInput } from '$lib/platform/http/attachments';
import { NotDispatchedError } from '$lib/platform/http/errors';
import { toAppError, type ApiErrorCode, type AppError } from '$lib/proto';

const UNCONFIRMED_CODES: readonly ApiErrorCode[] = [
	'timeout',
	'unavailable',
	'storage_error',
	'unknown'
];
/** Refusals that say "not now": a replay of the same command may still succeed, so it stays held. */
const RETRY_LATER_CODES: readonly ApiErrorCode[] = ['rate_limited', 'not_ready'];

/** The save may or may not have been applied: only a replay of the same command can tell. */
export function isUnconfirmedSave(failure: AppError) {
	return failure.source !== 'api' || UNCONFIRMED_CODES.includes(failure.code);
}

type RegistrationFailure =
	/** Hold `pending` (or nothing) for retry: the outcome is unknown, or no held registration was refused. */
	| { kind: 'kept'; pending: RegisterFileInput | undefined }
	/**
	 * The Office refused the held registration for good, so a replay can never succeed: stop holding it.
	 * `missing`: it answered 404 `not_found`, which covers both a missing upload and a hidden target.
	 */
	| { kind: 'refused'; missing: boolean };

/** Settle the held registration after `sent` (undefined when nothing was registered, e.g. an update) failed with `err`. */
export function settleRegistrationFailure(
	err: unknown,
	sent: RegisterFileInput | undefined,
	pending: RegisterFileInput | undefined
): RegistrationFailure {
	const failure = toAppError(err);
	const unconfirmed = isUnconfirmedSave(failure);
	const status = err && typeof err === 'object' && 'status' in err ? err.status : undefined;
	// A 401 ended the session before anything was dispatched: replay the same command after sign-in.
	const refused =
		failure.source === 'api' &&
		!unconfirmed &&
		!RETRY_LATER_CODES.includes(failure.code) &&
		status !== 401;
	if (pending !== undefined && sent === pending && refused) {
		return { kind: 'refused', missing: failure.code === 'not_found' && status === 404 };
	}
	if (sent && unconfirmed && !(err instanceof NotDispatchedError))
		return { kind: 'kept', pending: sent };
	return { kind: 'kept', pending };
}
