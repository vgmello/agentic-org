import type { ApiErrorCode } from '$lib/proto';

export class ChecklistWriteRefusal extends Error {
	readonly source = 'api';

	constructor(
		readonly code: ApiErrorCode,
		message: string
	) {
		super(message);
		this.name = 'ChecklistWriteRefusal';
	}
}
