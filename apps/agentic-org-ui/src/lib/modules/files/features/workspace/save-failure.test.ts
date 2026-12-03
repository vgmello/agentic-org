import { describe, expect, it } from 'vitest';
import type { RegisterFileInput } from '$lib/platform/http/attachments';
import { settleRegistrationFailure } from './save-failure';

describe('settleRegistrationFailure', () => {
	it('stops holding a replayed registration the Office answered 404 not_found, whatever its text', () => {
		const pending: RegisterFileInput = {
			command_id: 'cmd-1',
			target_kind: 'project',
			target_id: 'project-1',
			upload_id: 'upload-1'
		};
		const refused = { source: 'api', code: 'not_found', message: 'project not found', status: 404 };
		expect(settleRegistrationFailure(refused, pending, pending)).toEqual({
			kind: 'refused',
			missing: true
		});
	});

	it('keeps holding a replayed registration when the session ended (401), so sign-in can replay it', () => {
		const pending: RegisterFileInput = {
			command_id: 'cmd-1',
			target_kind: 'user_private',
			upload_id: 'upload-1'
		};
		const ended = { source: 'api', code: 'not_authorized', message: 'Sign in again.', status: 401 };
		expect(settleRegistrationFailure(ended, pending, pending)).toEqual({ kind: 'kept', pending });
	});
});
