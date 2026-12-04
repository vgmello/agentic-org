import { asArr, asNum, asRec, asStr } from '$lib/platform/http/decode';
import { unwrapGatewayResult, type GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import type {
	FileAction,
	SessionEntry,
	SessionFormat,
	SessionLog
} from './features/session-log/entries';
import { diffFromPatch } from './features/session-log/entries';

function malformed(): never {
	throw { source: 'api', code: 'unavailable', message: 'Invalid session log response.' };
}

function format(value: unknown): SessionFormat {
	switch (value) {
		case 'claude':
		case 'codex':
		case 'agy':
		case 'gemini':
		case 'kimi':
		case 'pi':
			return value;
		default:
			return 'unknown';
	}
}

function fileAction(value: unknown): FileAction {
	if (value === 'read' || value === 'edit' || value === 'delete') return value;
	return value === 'write' ? 'edit' : 'reference';
}

function addFileSummaries(entries: SessionEntry[], raw: unknown, prefix: string) {
	const paths = new Set(entries.flatMap((entry) => (entry.kind === 'file' ? [entry.path] : [])));
	for (const [index, item] of asArr(raw).entries()) {
		const file = asRec(item);
		const path = asStr(file?.path);
		if (!path || paths.has(path)) continue;
		paths.add(path);
		for (const [operationIndex, operation] of asArr(file?.operations).entries()) {
			entries.push({
				id: `${prefix}-file-${index}-${operationIndex}`,
				kind: 'file',
				path,
				action: fileAction(operation)
			});
		}
	}
}

function decodeEntries(raw: unknown[], prefix: string): SessionEntry[] {
	return raw.flatMap((value, index): SessionEntry[] => {
		const r = asRec(value);
		if (!r || !asStr(r.kind) || !asStr(r.id) || asNum(r.turn_index) === undefined)
			return malformed();
		const base = { id: `${prefix}-${index}`, at: asStr(r.timestamp) };
		const text = asStr(r.text) ?? '';
		switch (r.kind) {
			case 'user_message':
			case 'assistant_message':
				return [
					{ ...base, kind: 'message', role: r.kind === 'user_message' ? 'user' : 'assistant', text }
				];
			case 'tool_call':
				return [
					{
						...base,
						kind: 'tool_call',
						callId: asStr(r.tool_use_id),
						tool: asStr(r.tool_name) ?? 'Tool',
						summary: text,
						input: JSON.stringify(r.tool_input ?? '', null, 2)
					}
				];
			case 'tool_result':
				return [
					{
						...base,
						kind: 'tool_result',
						callId: asStr(r.tool_use_id),
						ok: r.is_error !== true,
						output: asStr(r.tool_output) ?? text
					}
				];
			case 'file_event': {
				const preview = asStr(r.diff_preview);
				const diff = preview ? diffFromPatch(preview.split('\n')) : [];
				return [
					{
						...base,
						kind: 'file',
						path: asStr(r.file_path) ?? '',
						action: fileAction(r.file_action),
						diff: diff.length || !preview ? diff : [{ op: 'context', text: preview }]
					}
				];
			}
			case 'usage':
				return [];
			case 'subagent_run': {
				const child = asRec(r.subagent);
				const nested = decodeEntries(asArr(child?.entries), base.id);
				addFileSummaries(nested, child?.files, base.id);
				return [
					{
						...base,
						kind: 'notice',
						text: child
							? `Subagent: ${asStr(child.label) ?? asStr(child.agent_id) ?? 'Unknown'}`
							: text
					},
					...nested
				];
			}
			default:
				return [{ ...base, kind: 'notice', text: text || asStr(r.raw_type) || 'Transcript entry' }];
		}
	});
}

export async function readTranscript(
	http: GatewayHttpTransport,
	organizationId: string,
	memberId: string,
	runId: string,
	signal?: AbortSignal
): Promise<SessionLog> {
	const reply = await http.read(
		`/api/v1/organizations/${encodeURIComponent(organizationId)}/agents/${encodeURIComponent(memberId)}/sessions/${encodeURIComponent(runId)}/transcript`,
		signal
	);
	if (
		reply.status === 403 ||
		reply.status === 401 ||
		asRec(asRec(reply.body)?.error)?.code === 'not_authorized'
	)
		throw { source: 'api', code: 'not_authorized', message: 'Access denied.' };
	const r = unwrapGatewayResult(reply, 'Session log could not be loaded.');
	if (
		r.employee_id !== memberId ||
		r.session_id !== runId ||
		!Array.isArray(r.entries) ||
		typeof r.truncated !== 'boolean' ||
		!asStr(r.format)
	)
		return malformed();
	const entries = decodeEntries(r.entries, 'entry');
	addFileSummaries(entries, r.files, 'summary');
	const usage = asRec(r.usage);
	if (usage)
		entries.push({
			id: 'usage',
			kind: 'usage',
			inputTokens: asNum(usage.input_tokens),
			outputTokens: asNum(usage.output_tokens),
			cachedTokens: asNum(usage.cache_read_tokens),
			complete: !r.truncated
		});
	if (r.truncated)
		entries.push({
			id: 'truncated',
			kind: 'notice',
			text: 'This transcript is truncated. Some entries are not shown.'
		});
	return {
		memberId,
		runId,
		format: format(r.format),
		truncated: r.truncated,
		nextCursor: asNum(r.next_cursor),
		entries
	};
}
