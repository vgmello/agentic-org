import { newUuidV7 } from '$lib/platform/http/clock';
import { appSession } from '$lib/platform/auth/app-session.svelte';
import { decodeAttachmentMetaList } from '$lib/platform/http/attachments-meta';
import {
	asApiErrorCode,
	gatewayStatusCode,
	isRefusalStatus,
	type GatewayHttpTransport,
	type GatewayReply
} from '$lib/platform/http/gateway-errors';
import type { AppError } from '$lib/proto';
import type { InboxApi } from './api';
import { approvalAction, requestAction, type ToolApproval } from './http-actions';
import { appendPendingExternalAuth } from './http-external-auth';
import { appendSnoozedChatItems } from './http-snoozed';
import { extractMessageId, openMailboxCoverage } from './open-mailbox';
import {
	KIND_WORD,
	type InboxItem,
	type InboxKind,
	type InboxPerson,
	type InboxRequest
} from './types';
import { readFeedPositions } from '$lib/platform/http/event-cursor';
import { asNum, asRec, asStr, type Rec } from '$lib/platform/http/decode';
import { decodeDeliveredBecause } from '$lib/platform/http/delivery-reason';

const KINDS: ReadonlySet<string> = new Set(['approval', 'question', 'decision', 'problem']);

const optField = <K extends string, V>(key: K, value: V | undefined): Partial<Record<K, V>> =>
	value === undefined ? {} : ({ [key]: value } as Partial<Record<K, V>>);
const msToIso = (v: unknown): string | undefined => {
	const n = asNum(v);
	return n !== undefined ? new Date(n).toISOString() : undefined;
};

const unreachableError = (message: string): AppError => ({
	source: 'api',
	code: 'unavailable',
	message
});

function unwrapInboxReply(reply: GatewayReply, fallbackMessage: string): Rec {
	const root = asRec(reply.body);
	if (reply.status !== 200 || root?.ok === false || root?.error) {
		const err = asRec(root?.error);
		throw {
			source: 'api',
			code: err ? asApiErrorCode(err.code) : gatewayStatusCode(reply.status),
			message: asStr(err?.message) || fallbackMessage
		} satisfies AppError;
	}
	const result = asRec(root?.result);
	if (!result) throw unreachableError(fallbackMessage);
	return result;
}

function mapPerson(raw: unknown, storedName?: string): InboxPerson {
	const nameHint = storedName?.trim() || undefined;
	if (typeof raw === 'string' && raw) return { id: raw, name: nameHint ?? raw, kind: 'agent' };
	const r = asRec(raw);
	const id = asStr(r?.id) ?? 'unknown';
	const name = asStr(r?.name) ?? asStr(r?.display_name) ?? nameHint ?? id;
	const kind = r?.kind === 'person' ? 'person' : 'agent';
	return { id, name, kind };
}

function mapRef(raw: unknown): { id: string; name: string } | undefined {
	if (typeof raw === 'string' && raw) return { id: raw, name: raw };
	const r = asRec(raw);
	const id = asStr(r?.id);
	return id ? { id, name: asStr(r?.name) ?? id } : undefined;
}

function hasRawStringOptions(raw: unknown): boolean {
	return Array.isArray(raw) && raw.some((entry) => typeof entry === 'string' && entry.length > 0);
}

function decodeOpenTarget(
	target: string | undefined,
	id: string | undefined,
	label: string
): InboxItem['open'] {
	if (!id) return undefined;
	if (target === 'message' || target === 'ask' || target === 'chat') {
		return { path: `/chat?m=${encodeURIComponent(id)}`, label };
	}
	if (target === 'conversation') {
		return { path: `/chat?c=${encodeURIComponent(id)}`, label };
	}
	return undefined;
}

function extractOpenFromActions(raw: unknown, reference: string): InboxItem['open'] {
	if (Array.isArray(raw)) {
		for (const entry of raw) {
			const r = asRec(entry);
			if (asStr(r?.type) !== 'open') continue;
			const open = asRec(r?.open);
			const mapped = decodeOpenTarget(
				asStr(open?.target),
				asStr(open?.id),
				asStr(r?.label) || 'Open in Chat'
			);
			if (mapped) return mapped;
		}
	}
	const msgId = extractMessageId(reference);
	return msgId
		? { path: `/chat?m=${encodeURIComponent(msgId)}`, label: 'Open in Chat' }
		: undefined;
}

// The one place wire `source` values become words; unknown sources fall back to the kind.
const SOURCE_LABELS: Record<string, string> = {
	approval: 'Chat approval',
	ask: 'Chat ask',
	mailbox: 'Chat message',
	org: 'Organization',
	reviews: 'Review',
	tool_approval: 'Tool approval'
};

function sourceLabel(source: string | undefined, kind: InboxKind): string {
	if (source && Object.hasOwn(SOURCE_LABELS, source)) return SOURCE_LABELS[source];
	if (!source || source === 'chat' || source === 'messaging') {
		return kind === 'approval' ? (source ? 'Chat approval' : 'Approval') : 'Chat ask';
	}
	return KIND_WORD[kind];
}

function mapHandled(
	r: Rec,
	state: 'open' | 'snoozed' | 'handled',
	fallbackIso: string
): InboxItem['handled'] {
	if (state !== 'handled') return undefined;
	return {
		outcome: asStr(r.outcome) ?? 'Handled',
		at: msToIso(r.handled_at_ms) ?? fallbackIso
	};
}

function mapWireInboxItem(
	raw: unknown,
	fallbackIso: string,
	actionDecode: typeof import('./http-wire-actions')
): CachedItem | undefined {
	const r = asRec(raw);
	const reference = asStr(r?.ref) ?? asStr(r?.reference);
	const summary = asStr(r?.summary);
	if (!r || !reference || !summary) return undefined;
	const rawKind = asStr(r.kind) ?? 'question';
	const kind: InboxKind = KINDS.has(rawKind) ? (rawKind as InboxKind) : 'question';
	const state: 'open' | 'snoozed' | 'handled' =
		r.state === 'handled' ? 'handled' : r.state === 'snoozed' ? 'snoozed' : 'open';
	const rawSource = asStr(r.source);
	const deliveredBecause = decodeDeliveredBecause(r.delivered_because);
	// Bare label strings must never be submitted as option IDs.
	const { choices, questions, optionIds, structured, inlineReply } = actionDecode.decodeAskOptions(
		r,
		kind,
		rawSource
	);
	const approval = state === 'handled' ? undefined : actionDecode.decodeToolApproval(r.actions);
	const chatBacked = Boolean(extractMessageId(reference));
	// Only offer actions act() can carry out: chat-backed items or a decoded tool approval.
	const actions =
		approval?.actions ??
		(!chatBacked
			? []
			: actionDecode.mapActions({
					raw: r.actions,
					source: rawSource,
					kind,
					hasChoiceIds: !!choices?.length,
					hasBareOptions: hasRawStringOptions(r.options),
					structured,
					inlineReply,
					dismissable: r.dismissable === true,
					state
				}));
	const recordedCreatedAt = msToIso(r.created_at_ms);
	const attachments = decodeAttachmentMetaList(r.attachments);
	const ref = rawSource === 'tool_approval' ? asRec(r.work_ref) : undefined;
	const key = asStr(ref?.key)?.trim();
	const title = asStr(ref?.title)?.trim();
	const preview = rawSource === 'tool_approval' ? asStr(r.command_preview)?.trim() : undefined;
	return {
		rawSource,
		optionIds,
		...optField('approval', approval),
		item: {
			id: reference,
			fromOpenInbox: true,
			...(key && title ? { work_ref: { key, title } } : {}),
			...(preview ? { command_preview: preview } : {}),
			...(attachments.length ? { attachments } : {}),
			kind,
			source:
				deliveredBecause === 'announcement' ? 'Chat announcement' : sourceLabel(rawSource, kind),
			...optField('delivered_because', deliveredBecause),
			title: summary,
			who: mapPerson(r.member, asStr(r.member_name)),
			...optField('team', mapRef(r.team)),
			...optField('project', mapRef(r.project)),
			why: asStr(r.context) ?? summary,
			...optField('recommendation', asStr(r.recommendation) || undefined),
			created_at: recordedCreatedAt ?? fallbackIso,
			...(recordedCreatedAt ? {} : { created_at_inferred: true }),
			...optField('expires_at', msToIso(r.expires_at_ms)),
			actions,
			// Tool approvals only decode allow_once, so the button names that scope.
			...(approval?.actions.includes('approve') ? { approve_label: 'Allow once' } : {}),
			...optField('choices', choices),
			...optField('questions', questions),
			...optField('open', extractOpenFromActions(r.actions, reference)),
			snoozeable: chatBacked,
			state,
			...optField('snoozed_until', asStr(r.snoozed_until)),
			...optField('snooze_note', asStr(r.snooze_note) || undefined),
			...optField('handled', mapHandled(r, state, fallbackIso))
		}
	};
}

type CachedItem = {
	item: InboxItem;
	rawSource?: string;
	approval?: ToolApproval;
	optionIds?: Partial<Record<'approve' | 'deny', string>>;
};

export interface HttpInboxApiOptions {
	http: GatewayHttpTransport;
	subscribe?: (...args: Parameters<InboxApi['subscribe']>) => () => void;
	now?: () => string;
	newId?: () => string;
}

/**
 * Production HTTP adapter for the unified Inbox (`/api/v1/organizations/{org}/inbox` + chat answer/reply/done).
 * Fails closed on gateway errors and never falls back to browser mocks.
 */
export function createHttpInboxApi({
	http,
	subscribe,
	now = () => new Date().toISOString(),
	newId = newUuidV7
}: HttpInboxApiOptions): InboxApi {
	const cachedItems = new Map<string, Map<string, CachedItem>>();
	const snoozedErrors = new Map<string, string>();
	const listSeqByOrg = new Map<string, number>();
	const localListeners = new Map<string, Set<() => void>>();
	// Tool-approval command IDs kept for a retry of the same attempt after an unknown outcome.
	// Keys hold the user's deny reason, so a sign-out or account switch drops them.
	const unsettledIds = new Map<string, string>();
	appSession.onSessionEnded(() => unsettledIds.clear());

	function notify(orgId: string) {
		for (const listener of localListeners.get(orgId) ?? []) listener();
	}

	return Object.freeze<InboxApi>({
		snoozedError(organizationId: string): string | undefined {
			return snoozedErrors.get(organizationId);
		},

		async list(organizationId, signal, onOpenInbox, onSnoozedChat, onPositions) {
			const seq = (listSeqByOrg.get(organizationId) ?? 0) + 1;
			listSeqByOrg.set(organizationId, seq);
			let reply: GatewayReply;
			try {
				const inboxPath = `/api/v1/organizations/${encodeURIComponent(organizationId)}/inbox`;
				reply = await http.read(inboxPath, signal, { retainRefusalOnCancel: true });
			} catch (err) {
				if (signal?.aborted) throw err;
				throw unreachableError('The Inbox could not be reached.');
			}
			if (isRefusalStatus(reply.status)) onOpenInbox?.({ references: [], denied: true });
			const result = unwrapInboxReply(reply, 'The Inbox could not be loaded.');
			onOpenInbox?.(openMailboxCoverage(result));
			onPositions?.(readFeedPositions(result));
			const asOf = asStr(result.as_of) ?? now();
			// Structured ask decoding belongs to the inbox read, not the shell's first-paint closure.
			const actionDecode = await import('./http-wire-actions');
			const mapped = (Array.isArray(result.items) ? result.items : [])
				.map((entry) => mapWireInboxItem(entry, asOf, actionDecode))
				.filter((x): x is CachedItem => x !== undefined);
			const [{ error: nextSnoozedError, coverage: snoozedChatCoverage }] = await Promise.all([
				appendSnoozedChatItems(
					{ http, unwrapInboxReply, extractMessageId },
					organizationId,
					asOf,
					cachedItems.get(organizationId)?.values() ?? [],
					mapped,
					signal
				),
				appendPendingExternalAuth(http, organizationId, asOf, mapped, signal)
			]);
			onSnoozedChat?.(snoozedChatCoverage);
			// Guard cache and snoozedError against stale overlapping list() refreshes.
			if (listSeqByOrg.get(organizationId) === seq) {
				if (nextSnoozedError) snoozedErrors.set(organizationId, nextSnoozedError);
				else snoozedErrors.delete(organizationId);
				cachedItems.set(organizationId, new Map(mapped.map((m) => [m.item.id, m])));
			}
			return mapped.map((m) => m.item);
		},

		async act(organizationId: string, itemId: string, request: InboxRequest): Promise<InboxItem> {
			const msgId = extractMessageId(itemId);
			const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}`;
			const cached = cachedItems.get(organizationId)?.get(itemId);
			const approval = cached?.approval;
			const attemptKey = JSON.stringify([organizationId, itemId, request]);
			const commandId = approval ? (unsettledIds.get(attemptKey) ?? newId()) : '';
			const action = approval
				? approvalAction({ base, approval, request, commandId })
				: msgId
					? requestAction({
							base,
							msgId,
							request,
							rawSource: cached?.rawSource,
							choices: cached?.item.choices,
							optionIds: cached?.optionIds,
							newId
						})
					: undefined;
			if (!action) {
				throw {
					source: 'api',
					code: 'unsupported',
					message: 'This inbox item cannot be acted on from the browser yet.'
				} satisfies AppError;
			}
			let reply: GatewayReply;
			try {
				reply = await http.submit(action.path, action.body);
			} catch {
				if (approval) unsettledIds.set(attemptKey, commandId);
				throw unreachableError('The Inbox action could not be reached.');
			}
			unsettledIds.delete(attemptKey);
			unwrapInboxReply(reply, 'The Inbox action was refused.');

			const updated: InboxItem = cached
				? {
						...cached.item,
						state: 'handled',
						actions: [],
						handled: { outcome: action.outcome, by: 'you', at: now() }
					}
				: {
						id: itemId,
						kind: request.type === 'approve' || request.type === 'deny' ? 'approval' : 'question',
						source: 'Chat ask',
						title: itemId,
						who: { id: 'unknown', name: 'Unknown', kind: 'agent' },
						why: '',
						created_at: now(),
						actions: [],
						state: 'handled',
						handled: { outcome: action.outcome, by: 'you', at: now() }
					};
			delete updated.snoozedChatMessageId;
			cachedItems.get(organizationId)?.set(itemId, { item: updated, rawSource: cached?.rawSource });
			notify(organizationId);
			return updated;
		},

		async defer(
			organizationId: string,
			itemId: string,
			untilIso: string,
			note?: string
		): Promise<InboxItem> {
			const msgId = extractMessageId(itemId);
			if (!msgId) {
				throw {
					source: 'api',
					code: 'unsupported',
					message: 'This inbox item cannot be snoozed from the browser yet.'
				} satisfies AppError;
			}
			const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}`;
			const trimmedNote = note?.trim();
			let reply: GatewayReply;
			try {
				reply = await http.submit(`${base}/chat/defer`, {
					id: msgId,
					until: { type: 'until', at: untilIso },
					...(trimmedNote ? { note: trimmedNote } : {})
				});
			} catch {
				throw unreachableError('The Inbox snooze action could not be reached.');
			}
			const result = unwrapInboxReply(reply, 'Could not snooze this inbox item.');
			const cached = cachedItems.get(organizationId)?.get(itemId);
			const snoozedUntil = asStr(result.snoozed_until) ?? untilIso;
			const snoozeNote = asStr(result.snooze_note) ?? (trimmedNote || undefined);
			const updated: InboxItem = cached
				? {
						...cached.item,
						state: 'snoozed',
						snoozed_until: snoozedUntil,
						...(snoozeNote ? { snooze_note: snoozeNote } : { snooze_note: undefined })
					}
				: {
						id: itemId,
						kind: 'question',
						source: 'Chat message',
						title: itemId,
						who: { id: 'unknown', name: 'Unknown', kind: 'agent' },
						why: '',
						created_at: now(),
						actions: ['reply', 'dismiss'],
						state: 'snoozed',
						snoozed_until: snoozedUntil,
						...(snoozeNote ? { snooze_note: snoozeNote } : {})
					};
			cachedItems.get(organizationId)?.set(itemId, { ...cached, item: updated });
			notify(organizationId);
			return updated;
		},

		async unsnooze(organizationId: string, itemId: string): Promise<InboxItem> {
			const msgId = extractMessageId(itemId);
			if (!msgId) {
				throw {
					source: 'api',
					code: 'unsupported',
					message: 'This inbox item cannot be unsnoozed from the browser yet.'
				} satisfies AppError;
			}
			const base = `/api/v1/organizations/${encodeURIComponent(organizationId)}`;
			let reply: GatewayReply;
			try {
				reply = await http.submit(`${base}/chat/unsnooze`, { id: msgId });
			} catch {
				throw unreachableError('The Inbox un-snooze action could not be reached.');
			}
			unwrapInboxReply(reply, 'Could not un-snooze this inbox item.');
			const cached = cachedItems.get(organizationId)?.get(itemId);
			const baseItem: InboxItem = cached
				? { ...cached.item }
				: {
						id: itemId,
						kind: 'question',
						source: 'Chat message',
						title: itemId,
						who: { id: 'unknown', name: 'Unknown', kind: 'agent' },
						why: '',
						created_at: now(),
						actions: ['reply', 'dismiss'],
						state: 'open'
					};
			delete baseItem.snoozedChatMessageId;
			delete baseItem.snoozed_until;
			delete baseItem.snooze_note;
			baseItem.state = 'open';
			cachedItems.get(organizationId)?.set(itemId, { ...cached, item: baseItem });
			notify(organizationId);
			return baseItem;
		},

		async subscribe(organizationId, positions, onChange) {
			const set = localListeners.get(organizationId) ?? new Set();
			localListeners.set(organizationId, set.add(onChange));
			const stopStream = subscribe?.(organizationId, positions, onChange);
			return () => {
				set.delete(onChange);
				stopStream?.();
			};
		}
	});
}
