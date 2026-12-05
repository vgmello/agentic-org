// Idempotent HTTP update call and field validators for provider connections
// (`POST /api/v1/organizations/{org}/provider-connections/update`, `ProviderConnectionUpdateParams`).
// Validation mirrors `crates/org-office/src/organization/features/provider_pools.rs` (`validate_endpoint_url`
// and `validate_connection_update`) and `records::is_line`.
import { newId } from '$lib/modules/organization/commands';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { asNum, asRec, asStr } from '$lib/platform/http/decode';
import type { GatewayReply } from '$lib/platform/http/gateway-errors';

export const MAX_TEXT_CHARS = 200;
export const MAX_CONCURRENT_TURNS = 1000;
const MAX_ENDPOINT_URL_LEN = 2048;

export interface UpdateProviderConnectionParams {
	/** Caller-supplied idempotency key; when omitted, `updateProviderConnection` mints a fresh one. */
	commandId?: string;
	connectionId: string;
	expectedVersion: number;
	name?: string;
	endpointUrl?: string;
	clearEndpointUrl?: boolean;
	enabled?: boolean;
	archived?: boolean;
	maxConcurrentTurns?: number;
}

export interface ConnectionUpdateResult {
	id: string;
	revision: number;
	generation: number;
}

export type UpdateConnectionOutcome =
	| { ok: true; result: ConnectionUpdateResult }
	| {
			ok: false;
			status: number;
			/** True for definite 4xx refusals (excluding 408/429); callers must drop the idempotency key. */
			definite: boolean;
			/** True on 409 / `conflict` (stale revision or active profile reference). */
			conflict: boolean;
			code?: string;
			field?: string;
			message: string;
	  };

export interface UpdateConnectionDeps {
	submit(path: string, body: unknown, signal?: AbortSignal): Promise<GatewayReply>;
	newId(): string;
}

const defaultDeps: UpdateConnectionDeps = {
	submit: (path, body, signal) => appSession.controller().submit(path, body, signal),
	newId
};

const isHidden = (c: number) =>
	c <= 0x1f ||
	(c >= 0x7f && c <= 0x9f) ||
	c === 0x115f ||
	c === 0x1160 ||
	c === 0x180e ||
	c === 0x200b ||
	c === 0x2028 ||
	c === 0x2029 ||
	(c >= 0x202a && c <= 0x202e) ||
	(c >= 0x2060 && c <= 0x2064) ||
	(c >= 0x2066 && c <= 0x206f) ||
	c === 0x3164 ||
	c === 0xfeff ||
	c === 0xffa0 ||
	(c >= 0xfff9 && c <= 0xfffb) ||
	(c >= 0xe0000 && c <= 0xe007f) ||
	(c >= 0xe0100 && c <= 0xe01ef);

/** Matches server `records::is_line` (1..=200 chars, no control or invisible characters). */
export function isValidLine(text: string): boolean {
	const chars = [...text];
	return (
		chars.length > 0 &&
		chars.length <= MAX_TEXT_CHARS &&
		!chars.some((c) => isHidden(c.codePointAt(0) ?? 0))
	);
}

function parseValidPort(raw: string): number | undefined {
	if (!/^\d+$/.test(raw)) return undefined;
	const port = Number(raw);
	return Number.isInteger(port) && port >= 1 && port <= 65535 ? port : undefined;
}

function splitAuthorityHostPort(authority: string): { host: string; port?: number } | undefined {
	if (authority.startsWith('[')) {
		const close = authority.indexOf(']');
		if (close === -1) return undefined;
		const ipv6 = authority.slice(1, close);
		if (!ipv6 || !/^[0-9a-fA-F:.]+$/.test(ipv6)) return undefined;
		const tail = authority.slice(close + 1);
		if (!tail) return { host: ipv6 };
		if (!tail.startsWith(':')) return undefined;
		const port = parseValidPort(tail.slice(1));
		return port !== undefined ? { host: ipv6, port } : undefined;
	}
	if (authority.includes('[') || authority.includes(']')) return undefined;
	const colon = authority.indexOf(':');
	let host = authority;
	let port: number | undefined;
	if (colon !== -1) {
		host = authority.slice(0, colon);
		port = parseValidPort(authority.slice(colon + 1));
		if (port === undefined) return undefined;
	}
	if (!host || !/^[A-Za-z0-9.-]+$/.test(host)) return undefined;
	return { host, port };
}

/** Matches server `validate_endpoint_url`: `https://` or loopback `http://`, no credentials/whitespace/backslash. */
export function isValidEndpointUrl(url: string): boolean {
	if (
		!url ||
		url.length > MAX_ENDPOINT_URL_LEN ||
		url.includes('\\') ||
		/\s/.test(url) ||
		[...url].some((c) => isHidden(c.codePointAt(0) ?? 0))
	) {
		return false;
	}
	let isHttp = false;
	let rest: string;
	if (url.startsWith('https://')) {
		rest = url.slice('https://'.length);
	} else if (url.startsWith('http://')) {
		isHttp = true;
		rest = url.slice('http://'.length);
	} else {
		return false;
	}
	const authority = rest.split(/[/?#]/, 1)[0] ?? '';
	if (!authority || authority.includes('@')) return false;
	const parsed = splitAuthorityHostPort(authority);
	if (!parsed) return false;
	if (isHttp) {
		return parsed.host === 'localhost' || parsed.host === '127.0.0.1' || parsed.host === '::1';
	}
	return parsed.host.length > 0;
}

/** Builds the exact snake_case `ProviderConnectionUpdateParams` JSON body (`#[serde(deny_unknown_fields)]`). */
export function buildUpdateConnectionPayload(
	params: UpdateProviderConnectionParams,
	commandId: string
): Record<string, unknown> {
	const body: Record<string, unknown> = {
		command_id: commandId,
		connection_id: params.connectionId,
		expected_version: params.expectedVersion
	};
	if (params.name !== undefined) body.name = params.name;
	if (params.clearEndpointUrl) {
		body.clear_endpoint_url = true;
	} else if (params.endpointUrl !== undefined) {
		body.endpoint_url = params.endpointUrl;
	}
	if (params.enabled !== undefined) body.enabled = params.enabled;
	if (params.archived !== undefined) body.archived = params.archived;
	if (params.maxConcurrentTurns !== undefined) {
		body.max_concurrent_turns = params.maxConcurrentTurns;
	}
	return body;
}

function decodeEntityOpResult(body: unknown): ConnectionUpdateResult | undefined {
	const root = asRec(body);
	const result = asRec(root?.result);
	const id = asStr(result?.id);
	const revision = asNum(result?.revision);
	const generation = asNum(result?.generation);
	if (!id || revision === undefined || generation === undefined) return undefined;
	return { id, revision, generation };
}

function decodeWireError(body: unknown): { code?: string; field?: string; message: string } {
	const root = asRec(body);
	const err = asRec(root?.error);
	return {
		code: asStr(err?.code),
		field: asStr(err?.field),
		message: asStr(err?.message) ?? ''
	};
}

/**
 * Sends `POST /api/v1/organizations/{org}/provider-connections/update` and classifies the HTTP reply
 * into confirmed success, definite 4xx refusal (caller clears idempotency key), or unconfirmed outcome
 * (caller keeps idempotency key for retry). Network/abort rejections propagate to the caller.
 */
export async function updateProviderConnection(
	organizationId: string,
	params: UpdateProviderConnectionParams,
	signal?: AbortSignal,
	deps: Partial<UpdateConnectionDeps> = {}
): Promise<UpdateConnectionOutcome> {
	const submit = deps.submit ?? defaultDeps.submit;
	const mintId = deps.newId ?? defaultDeps.newId;
	const commandId = params.commandId ?? mintId();
	const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/provider-connections/update`;
	const reply = await submit(path, buildUpdateConnectionPayload(params, commandId), signal);
	if (reply.status === 200 || reply.status === 201) {
		const decoded = decodeEntityOpResult(reply.body);
		if (decoded) return { ok: true, result: decoded };
		return {
			ok: false,
			status: reply.status,
			definite: false,
			conflict: false,
			message: 'The update may not have been saved. Try again.'
		};
	}
	const error = decodeWireError(reply.body);
	const definite =
		reply.status >= 400 && reply.status < 500 && reply.status !== 408 && reply.status !== 429;
	const conflict = reply.status === 409 || error.code === 'conflict';
	return {
		ok: false,
		status: reply.status,
		definite,
		conflict,
		...(error.code ? { code: error.code } : {}),
		...(error.field ? { field: error.field } : {}),
		message: error.message
	};
}
