import { API_ERROR_CODES, type ApiErrorCode, type AppError } from '$lib/proto';
import { readJsonObject, readResponse } from './wire';

export type GatewayReply = { status: number; body: unknown };

/** Per-call transport options. Absent means the default for every field. */
export interface GatewayRequestOptions {
	/**
	 * Keep a 403/404 whose status arrived before the caller cancelled. Only an adapter that treats
	 * that refusal as access evidence sets it, on the exact call that does so.
	 */
	retainRefusalOnCancel?: boolean;
}

export interface GatewayHttpTransport {
	read(path: string, signal?: AbortSignal, options?: GatewayRequestOptions): Promise<GatewayReply>;
	submit(
		path: string,
		body: unknown,
		signal?: AbortSignal,
		options?: GatewayRequestOptions
	): Promise<GatewayReply>;
	patch?(path: string, body: unknown, signal?: AbortSignal): Promise<GatewayReply>;
}

const KNOWN_CODES: ReadonlySet<string> = new Set(API_ERROR_CODES);

export function asApiErrorCode(code: unknown): ApiErrorCode {
	return typeof code === 'string' && KNOWN_CODES.has(code) ? (code as ApiErrorCode) : 'unknown';
}

/** A 403 or 404: the gateway refused access to, or hid, the resource. */
export function isRefusalStatus(status: number): status is 403 | 404 {
	return status === 403 || status === 404;
}

export function gatewayStatusCode(status: number): ApiErrorCode {
	if (status === 401 || status === 403) return 'not_authorized';
	if (status === 404) return 'not_found';
	if (status === 409) return 'conflict';
	if (status === 410) return 'expired';
	if (status === 411) return 'invalid_request';
	if (status === 413) return 'too_large';
	if (status === 415) return 'unsupported';
	if (status === 429) return 'rate_limited';
	if (status === 400 || status === 422) return 'invalid_request';
	return 'unavailable';
}

export function readGatewayAppError(
	body: unknown,
	fallbackCode: ApiErrorCode,
	fallbackMessage: string
): AppError {
	const root = body && typeof body === 'object' ? (body as Record<string, unknown>) : undefined;
	const err =
		root?.error && typeof root.error === 'object'
			? (root.error as Record<string, unknown>)
			: undefined;
	return {
		source: 'api',
		code: err ? asApiErrorCode(err.code) : fallbackCode,
		message: typeof err?.message === 'string' && err.message ? err.message : fallbackMessage
	};
}

export function unwrapGatewayResult(
	reply: GatewayReply,
	fallbackMessage: string
): Record<string, unknown> {
	if (reply.status !== 200 && reply.status !== 201) {
		throw readGatewayAppError(reply.body, gatewayStatusCode(reply.status), fallbackMessage);
	}
	let envelope: ReturnType<typeof readResponse<Record<string, unknown>>>;
	try {
		envelope = readResponse(reply.body, readJsonObject);
	} catch {
		throw {
			source: 'api',
			code: 'unavailable',
			message: fallbackMessage
		} satisfies AppError;
	}
	if ('error' in envelope) {
		throw {
			source: 'api',
			code: 'unavailable',
			message: fallbackMessage
		} satisfies AppError;
	}
	return envelope.result;
}
