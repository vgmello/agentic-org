import { asRec } from '$lib/platform/http/decode';
import { unwrapGatewayResult, type GatewayHttpTransport } from '$lib/platform/http/gateway-errors';
import type { SessionTranscriptWire } from './types';

export function agentPath(organizationId: string, memberId: string): string {
	return `/api/v1/organizations/${encodeURIComponent(organizationId)}/agents/${encodeURIComponent(memberId)}`;
}

export async function readTranscript(
	http: GatewayHttpTransport,
	organizationId: string,
	memberId: string,
	runId: string,
	signal?: AbortSignal,
	cursor?: number
): Promise<SessionTranscriptWire> {
	const reply = await http.read(
		`${agentPath(organizationId, memberId)}/sessions/${encodeURIComponent(runId)}/transcript${cursor === undefined ? '' : `?cursor=${encodeURIComponent(cursor)}`}`,
		signal
	);
	if (
		reply.status === 403 ||
		reply.status === 401 ||
		asRec(asRec(reply.body)?.error)?.code === 'not_authorized'
	)
		throw { source: 'api', code: 'not_authorized', message: 'Access denied.' };
	return { transcript: unwrapGatewayResult(reply, 'Session log could not be loaded.') };
}
