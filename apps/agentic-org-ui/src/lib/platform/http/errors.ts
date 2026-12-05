import type { GatewayError } from './wire';

/** Only an adapter that guarantees no dispatch occurred may throw this error. Never wrap send failures in it. */
export class NotDispatchedError extends Error {
	readonly code = 'invalid_request';
	constructor(message = 'The request could not be submitted.') {
		super(message);
		this.name = 'NotDispatchedError';
	}
}

export class EventStreamError extends Error {
	readonly status: number;
	readonly gatewayError?: GatewayError;

	constructor(status: number, gatewayError?: GatewayError, message?: string) {
		super(message ?? gatewayError?.message ?? `Event stream request failed (${status})`);
		this.name = 'EventStreamError';
		this.status = status;
		if (gatewayError) this.gatewayError = gatewayError;
	}
}
