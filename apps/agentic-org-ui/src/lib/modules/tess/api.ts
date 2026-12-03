import { appSession } from '$lib/platform/auth/app-session.svelte';
import { asRec, type Rec } from '$lib/platform/http/decode';
import { asStr, parseTessSseEvent, safeAppHref } from './tess-wire';
import type {
	TessApi,
	TessAskRequest,
	TessAskResult,
	TessProposalApplyResult,
	TessStreamEvent,
	TessStreamHandlers
} from './types';

export interface TextRefSegment {
	text: string;
	href?: string;
}

const CANONICAL_REF_RE = /\b(T-(?:[A-Z]+\d+|\d+)|BUG-\d+|REQ-\d+|P-\d+|TEAM-\d+)\b/g;

function hrefForCanonicalRef(ref: string): string {
	if (ref.startsWith('P-')) return `/projects`;
	if (ref.startsWith('TEAM-')) return `/teams`;
	return `/work/${encodeURIComponent(ref)}`;
}

/** Splits plain reply text into safe segments with auto-linked canonical entity refs (no HTML injection). */
export function splitCanonicalRefSegments(text: string): TextRefSegment[] {
	if (!text) return [];
	const segments: TextRefSegment[] = [];
	let lastIndex = 0;
	for (const match of text.matchAll(CANONICAL_REF_RE)) {
		const idx = match.index ?? 0;
		if (idx > lastIndex) segments.push({ text: text.slice(lastIndex, idx) });
		const ref = match[0];
		segments.push({ text: ref, href: hrefForCanonicalRef(ref) });
		lastIndex = idx + ref.length;
	}
	if (lastIndex < text.length) segments.push({ text: text.slice(lastIndex) });
	return segments;
}

export interface TessSessionTransport {
	submit: (
		path: string,
		body: unknown,
		signal?: AbortSignal
	) => Promise<{ status: number; body: unknown }>;
	openSseStream: (path: string, signal?: AbortSignal) => Promise<Response>;
}

export interface HttpTessApiOptions {
	session?: TessSessionTransport;
	maxEventBytes?: number;
}

const DEFAULT_MAX_SSE_BYTES = 1024 * 1024;

function defaultSessionTransport(): TessSessionTransport {
	return {
		submit: (path, body, signal) => appSession.controller().submit(path, body, signal),
		openSseStream: (path, signal) => appSession.controller().openSseStream(path, signal)
	};
}

function canonicalStreamPath(orgId: string, turnId: string): string {
	return `/api/v1/organizations/${encodeURIComponent(orgId)}/tess/turns/${encodeURIComponent(turnId)}/stream`;
}

function unwrapBodyResult(raw: unknown): Rec | undefined {
	const root = asRec(raw);
	return asRec(root?.result) ?? root;
}

/** Structured `WebErrorCode` spellings (crates/org-proto/src/web/outcome.rs:139); never message text. */
function mapApplyErrorCode(
	codeRaw?: string
): Extract<TessProposalApplyResult, { ok: false }>['code'] {
	if (codeRaw === 'conflict') return 'conflict';
	if (codeRaw === 'not_authorized' || codeRaw === 'owner_protected') return 'forbidden';
	if (codeRaw === 'expired') return 'expired';
	if (codeRaw === 'unavailable' || codeRaw === 'not_found') return 'unavailable';
	return 'error';
}

function dispatchSseBlock(rawBlock: string, onEvent: (ev: TessStreamEvent) => void): void {
	let eventType = '';
	const dataLines: string[] = [];
	for (const line of rawBlock.split('\n')) {
		if (!line || line.startsWith(':')) continue;
		if (line.startsWith('event:')) eventType = line.slice(6).trim();
		else if (line.startsWith('data:')) {
			dataLines.push(line.startsWith('data: ') ? line.slice(6) : line.slice(5));
		}
	}
	const parsed = parseTessSseEvent(eventType, dataLines.join('\n'));
	if (parsed) onEvent(parsed);
}

interface JsonReply {
	status: number;
	ok: boolean;
	body: unknown;
}

function createPostJson(session: TessSessionTransport) {
	return async (path: string, body: unknown, signal?: AbortSignal): Promise<JsonReply> => {
		const res = await session.submit(path, body, signal);
		return { status: res.status, ok: res.status >= 200 && res.status < 300, body: res.body };
	};
}

function createOpenStream(session: TessSessionTransport) {
	return (path: string, signal?: AbortSignal) => session.openSseStream(path, signal);
}

async function consumeSseBody(
	body: ReadableStream<Uint8Array>,
	maxEventBytes: number,
	onEvent: (ev: TessStreamEvent) => void
): Promise<void> {
	const reader = body.getReader();
	const decoder = new TextDecoder();
	let buffer = '';
	let sawTrailingCr = false;
	const appendChunk = (chunk: string) => {
		if (!chunk) return;
		const trimmed = sawTrailingCr && chunk.startsWith('\n') ? chunk.slice(1) : chunk;
		sawTrailingCr = trimmed.endsWith('\r');
		buffer += trimmed.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
	};
	try {
		while (true) {
			const { value, done } = await reader.read();
			if (done) break;
			appendChunk(decoder.decode(value, { stream: true }));
			if (buffer.length > maxEventBytes) {
				throw new Error('Tess stream exceeded maximum event size.');
			}
			let splitAt = buffer.indexOf('\n\n');
			while (splitAt !== -1) {
				dispatchSseBlock(buffer.slice(0, splitAt), onEvent);
				buffer = buffer.slice(splitAt + 2);
				splitAt = buffer.indexOf('\n\n');
			}
		}
		appendChunk(decoder.decode());
		if (buffer.trim()) dispatchSseBlock(buffer, onEvent);
	} finally {
		await reader.cancel().catch(() => {});
		reader.releaseLock();
	}
}

export function createHttpTessApi(options: HttpTessApiOptions = {}): TessApi {
	const session = options.session ?? defaultSessionTransport();
	const postJson = createPostJson(session);
	const openStream = createOpenStream(session);
	const maxEventBytes = options.maxEventBytes ?? DEFAULT_MAX_SSE_BYTES;

	return {
		async ask(
			organizationId: string,
			request: TessAskRequest,
			signal?: AbortSignal
		): Promise<TessAskResult> {
			const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/tess/ask`;
			try {
				const res = await postJson(path, request, signal);
				if (res.status === 404 || res.status === 501 || res.status === 503) {
					return {
						kind: 'unavailable',
						reason: 'Live Tess runtime endpoint is not available yet.'
					};
				}
				if (!res.ok) {
					const err = asRec(asRec(res.body)?.error);
					return {
						kind: 'unavailable',
						reason: asStr(err?.message) ?? `Tess request failed (${res.status}).`
					};
				}
				const data = unwrapBodyResult(res.body);
				if (data?.status === 'streaming' && asStr(data.turn_id)) {
					const turnId = asStr(data.turn_id)!;
					return {
						kind: 'streaming',
						turnId,
						streamUrl: canonicalStreamPath(organizationId, turnId)
					};
				}
				return {
					kind: 'fallback',
					turnId: asStr(data?.turn_id),
					fallbackAnswer: asStr(data?.fallback_answer),
					reason: asStr(data?.unavailable_reason) ?? 'No runtime configured for Tess.'
				};
			} catch {
				return { kind: 'unavailable', reason: 'Could not reach HQ for a live Tess turn.' };
			}
		},

		async streamTurn(
			organizationId: string,
			turnId: string,
			_streamUrl: string,
			handlers: TessStreamHandlers,
			signal?: AbortSignal
		): Promise<void> {
			const path = canonicalStreamPath(organizationId, turnId);
			try {
				const res = await openStream(path, signal);
				if (!res.ok || !res.body) {
					handlers.onError?.(`Stream unavailable (${res.status}).`);
					return;
				}
				await consumeSseBody(res.body, maxEventBytes, handlers.onEvent);
				handlers.onDone?.();
			} catch (err) {
				if (signal?.aborted) {
					handlers.onDone?.();
					return;
				}
				handlers.onError?.(err instanceof Error ? err.message : 'Lost live connection to Tess.');
			}
		},

		async cancelTurn(organizationId: string, turnId: string): Promise<boolean> {
			const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/tess/turns/${encodeURIComponent(turnId)}/cancel`;
			try {
				const res = await postJson(path, {});
				return res.ok;
			} catch {
				return false;
			}
		},

		async applyProposal(
			organizationId: string,
			proposalId: string,
			expectedRevision?: number
		): Promise<TessProposalApplyResult> {
			const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/tess/proposals/${encodeURIComponent(proposalId)}/apply`;
			try {
				// `ApplyBody.expected_revision: Option<u64>` (apps/agentic-org-web/src/api/tess_routes.rs:63-68).
				const res = await postJson(
					path,
					expectedRevision === undefined ? {} : { expected_revision: expectedRevision }
				);
				if (!res.ok) {
					const err = asRec(asRec(res.body)?.error);
					return {
						ok: false,
						code: mapApplyErrorCode(asStr(err?.code)),
						message: asStr(err?.message) ?? `Could not apply proposal (${res.status}).`
					};
				}
				const data = unwrapBodyResult(res.body);
				const rec = asRec(data?.receipt) ?? data;
				return {
					ok: true,
					receipt: {
						summary: asStr(rec?.summary) ?? 'Change applied.',
						entityHref: safeAppHref(rec?.entity_href ?? rec?.href),
						entityLabel: asStr(rec?.entity_label ?? rec?.label),
						appliedAt: asStr(rec?.applied_at)
					}
				};
			} catch {
				return {
					ok: false,
					code: 'unavailable',
					message: 'Could not reach HQ to apply this change.'
				};
			}
		},

		async dismissProposal(organizationId: string, proposalId: string): Promise<boolean> {
			const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/tess/proposals/${encodeURIComponent(proposalId)}/dismiss`;
			try {
				const res = await postJson(path, {});
				return res.ok;
			} catch {
				return false;
			}
		},

		async resetSession(organizationId: string): Promise<boolean> {
			const path = `/api/v1/organizations/${encodeURIComponent(organizationId)}/tess/session/reset`;
			try {
				const res = await postJson(path, {});
				return res.ok;
			} catch {
				return false;
			}
		}
	};
}

export const defaultTessApi: TessApi = createHttpTessApi();
