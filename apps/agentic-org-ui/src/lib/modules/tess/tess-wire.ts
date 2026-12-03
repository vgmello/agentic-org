// Decoders for the Tess SSE wire. Every shape here mirrors a Rust type; nothing is cast and
// malformed frames are dropped (undefined), unknown event names are ignored.
//   frames:  apps/agentic-org-web/src/api/tess_routes/stream.rs:354-414 (`format_turn_sse`)
//   types:   crates/org-proto/src/tess.rs

import { asNum, asRec, asStr as rawStr } from '$lib/platform/http/decode';
import { safeInternalPath } from '$lib/platform/http/safe-url';
import type {
	TessActionProposal,
	TessEntityRow,
	TessEntityTone,
	TessMetricCell,
	TessProposalParam,
	TessStreamEvent,
	TessToolCall,
	TessTurnOutcome,
	TessUiBlock
} from './types';

export const asStr = (v: unknown): string | undefined => {
	const s = rawStr(v);
	return s && s.length > 0 ? s : undefined;
};

export function safeAppHref(raw: unknown): string | undefined {
	return safeInternalPath(raw, { disallowApi: true });
}

/** `MAX_UI_FOLLOW_UPS` (crates/org-proto/src/tess.rs:26). */
const MAX_FOLLOW_UPS = 3;

function readTone(v: unknown): TessEntityTone | undefined {
	return v === 'ok' || v === 'warn' || v === 'bad' || v === 'accent' || v === 'muted'
		? v
		: undefined;
}

/** `TessTurnOutcome` (tess.rs:518-524); an unrecognised string is the `#[serde(other)]` case. */
function readOutcome(v: unknown): TessTurnOutcome | undefined {
	if (v === 'completed' || v === 'interrupted' || v === 'cancelled') return v;
	return typeof v === 'string' && v ? 'unknown' : undefined;
}

function paramValue(v: unknown): string | undefined {
	if (typeof v === 'string') return v;
	if (typeof v === 'number' || typeof v === 'boolean') return String(v);
	if (v === null || v === undefined) return undefined;
	return JSON.stringify(v);
}

/** `SuggestionView.input` is a JSON object (tess.rs:187); one row per key. */
function decodeParams(raw: unknown): TessProposalParam[] {
	const input = asRec(raw);
	if (!input) return [];
	const out: TessProposalParam[] = [];
	for (const [label, entry] of Object.entries(input)) {
		const value = paramValue(entry);
		if (value !== undefined) out.push({ label, value });
	}
	return out;
}

/**
 * Decodes `SuggestionView` (tess.rs:179-204). Only `pending` suggestions are actionable;
 * anything else, or a view missing a required field, is dropped.
 */
function decodeSuggestion(raw: unknown): TessActionProposal | undefined {
	const r = asRec(raw);
	const id = asStr(r?.id);
	const command = asStr(r?.command);
	const summary = asStr(r?.summary);
	if (!r || !id || !command || !summary || r.status !== 'pending' || !asRec(r.input)) {
		return undefined;
	}
	const preflightOk = r.preflight_ok !== false;
	return {
		id,
		kind: command,
		title: summary,
		summary: asStr(r.rationale),
		consequence: preflightOk ? undefined : asStr(r.preflight_note),
		risk: preflightOk ? 'reversible' : 'review',
		ctaLabel: 'Apply change',
		parameters: decodeParams(r.input),
		expectedRevision: asNum(r.expected_revision),
		status: 'pending'
	};
}

/** `UiEntityLink` (tess.rs:119-126): kind, id, key?, label, route. */
function decodeEntityLinks(raw: unknown): TessEntityRow[] {
	if (!Array.isArray(raw)) return [];
	const rows: TessEntityRow[] = [];
	for (const entry of raw) {
		const r = asRec(entry);
		const id = asStr(r?.id);
		const kind = asStr(r?.kind);
		const label = asStr(r?.label);
		if (!id || !kind || !label || asStr(r?.route) === undefined) continue;
		rows.push({
			id,
			ref: asStr(r?.key),
			title: label,
			badge: kind.replace(/_/g, ' '),
			href: safeAppHref(r?.route)
		});
	}
	return rows;
}

/** `UiNavigation` (tess.rs:143-150): label, route, entity_kind?, entity_id?. */
function decodeNavigation(raw: unknown): TessEntityRow[] {
	if (!Array.isArray(raw)) return [];
	const rows: TessEntityRow[] = [];
	for (const entry of raw) {
		const r = asRec(entry);
		const label = asStr(r?.label);
		const href = safeAppHref(r?.route);
		if (label && href) rows.push({ title: label, href });
	}
	return rows;
}

/** `UiMetric` (tess.rs:131-138): label, value, tone?, unit?. */
function decodeMetrics(raw: unknown): TessMetricCell[] {
	if (!Array.isArray(raw)) return [];
	const out: TessMetricCell[] = [];
	for (const entry of raw) {
		const r = asRec(entry);
		const label = asStr(r?.label);
		const value = asStr(r?.value);
		if (!label || !value) continue;
		out.push({ label, value, note: asStr(r?.unit), tone: readTone(r?.tone) });
	}
	return out;
}

/** `UiFollowUp` (tess.rs:155-158): label, prompt; at most MAX_UI_FOLLOW_UPS. */
function decodeFollowUps(raw: unknown): string[] {
	if (!Array.isArray(raw)) return [];
	const prompts: string[] = [];
	for (const entry of raw) {
		const prompt = asStr(asRec(entry)?.prompt);
		if (prompt && prompt.trim()) prompts.push(prompt);
	}
	return prompts.slice(0, MAX_FOLLOW_UPS);
}

/** Decodes the wire `UiBlock` (tess.rs:162-175) into the card blocks the panel renders. */
export function decodeUiBlock(raw: unknown): TessUiBlock[] {
	const r = asRec(raw);
	if (!r) return [];
	const title = asStr(r.title);
	const blocks: TessUiBlock[] = [];
	const links = decodeEntityLinks(r.entity_links);
	if (links.length > 0) blocks.push({ kind: 'entity_list', title, items: links });
	const metrics = decodeMetrics(r.metrics);
	if (metrics.length > 0) blocks.push({ kind: 'metrics', title, metrics });
	const nav = decodeNavigation(r.navigation);
	if (nav.length > 0) blocks.push({ kind: 'navigation', title, items: nav });
	const prompts = decodeFollowUps(r.follow_ups);
	if (prompts.length > 0) blocks.push({ kind: 'follow_ups', prompts });
	return blocks;
}

/** `tool.progress` (tess.rs:533-544): id, label, state, phase?, started_at?, duration_ms?. */
function decodeToolCall(r: Record<string, unknown>): TessToolCall | undefined {
	const id = asStr(r.id);
	const label = asStr(r.label);
	if (!id || !label) return undefined;
	const state: TessToolCall['state'] =
		r.state === 'done' ? 'done' : r.state === 'error' ? 'error' : 'running';
	return {
		id,
		label,
		state,
		startedAt: asNum(r.started_at) ?? Date.now(),
		durationMs: asNum(r.duration_ms)
	};
}

/** `TurnDone.follow_ups` is `Vec<String>` (tess.rs:559). */
function decodeFollowUpPrompts(raw: unknown): string[] {
	if (!Array.isArray(raw)) return [];
	return raw
		.filter((p): p is string => typeof p === 'string' && p.trim().length > 0)
		.slice(0, MAX_FOLLOW_UPS);
}

/**
 * Decodes one SSE frame. The event name comes from the `event:` line only; unknown names and
 * malformed payloads are dropped.
 */
export function parseTessSseEvent(
	eventType: string,
	dataText: string
): TessStreamEvent | undefined {
	if (!dataText.trim()) return undefined;
	let parsed: unknown;
	try {
		parsed = JSON.parse(dataText);
	} catch {
		return undefined;
	}
	const r = asRec(parsed);
	if (!r) return undefined;
	switch (eventType) {
		case 'turn.started': {
			const turnId = asStr(r.turn_id);
			return turnId ? { type: 'turn.started', turnId } : undefined;
		}
		case 'tool.progress': {
			const call = decodeToolCall(r);
			return call ? { type: 'tool.progress', call } : undefined;
		}
		case 'text.delta': {
			const delta = asStr(r.delta);
			return delta ? { type: 'text.delta', delta } : undefined;
		}
		case 'ui.block': {
			const blocks = decodeUiBlock(r.ui_block);
			return blocks.length > 0 ? { type: 'ui.block', blocks } : undefined;
		}
		case 'suggestion.created': {
			const proposal = decodeSuggestion(r.suggestion);
			if (!proposal) return undefined;
			return {
				type: 'ui.block',
				blocks: [{ kind: 'action_proposal', proposal }, ...decodeUiBlock(r.ui_block)]
			};
		}
		case 'turn.done': {
			const turnId = asStr(r.turn_id);
			const outcome = readOutcome(r.outcome);
			if (!turnId || !outcome) return undefined;
			return {
				type: 'turn.done',
				turnId,
				outcome,
				followUps: decodeFollowUpPrompts(r.follow_ups)
			};
		}
		case 'turn.error': {
			const message = asStr(r.message);
			return message ? { type: 'turn.error', message } : undefined;
		}
		default:
			return undefined;
	}
}
