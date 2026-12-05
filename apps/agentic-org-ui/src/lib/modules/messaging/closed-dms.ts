import { appSession } from '$lib/platform/auth/app-session.svelte';
import type { ChatMessage, Conversation } from './types';

const CLOSED_DMS_PREFIX = 'agentic-org.chat.closed-dms.';
const CLOSED_DMS_CALLER_KEY = 'agentic-org.chat.closed-dms.__caller';

export interface ClosedDmWatermark {
	seq: number;
	lastMessageMs: number;
	lastMessageId?: string;
}

export interface ClosedDmEntry {
	hiddenAtSeq: number;
	hiddenAtMs: number;
	hiddenAtMessageId?: string;
}

export type ClosedDmMap = Record<string, ClosedDmEntry>;

function storageKey(orgId: string, viewerId: string): string {
	return `${CLOSED_DMS_PREFIX}${encodeURIComponent(orgId)}.${encodeURIComponent(viewerId)}`;
}

function ensureCallerScope(): void {
	if (typeof window === 'undefined') return;
	const caller = appSession.callerScope;
	if (!caller) return;
	try {
		const stored = window.localStorage.getItem(CLOSED_DMS_CALLER_KEY);
		if (stored && stored !== caller) clearClosedDms();
		window.localStorage.setItem(CLOSED_DMS_CALLER_KEY, caller);
	} catch {
		/* Ignore storage unavailability. */
	}
}

function parseClosedDmsJson(raw: string | null): ClosedDmMap {
	if (!raw) return {};
	try {
		const parsed: unknown = JSON.parse(raw);
		if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
		const out: ClosedDmMap = {};
		for (const [id, entry] of Object.entries(parsed as Record<string, unknown>)) {
			if (!entry || typeof entry !== 'object' || Array.isArray(entry)) continue;
			const rec = entry as Record<string, unknown>;
			const hiddenAtSeq =
				typeof rec.hiddenAtSeq === 'number' && Number.isFinite(rec.hiddenAtSeq)
					? rec.hiddenAtSeq
					: 0;
			const hiddenAtMs =
				typeof rec.hiddenAtMs === 'number' && Number.isFinite(rec.hiddenAtMs) ? rec.hiddenAtMs : 0;
			const hiddenAtMessageId =
				typeof rec.hiddenAtMessageId === 'string' && rec.hiddenAtMessageId
					? rec.hiddenAtMessageId
					: undefined;
			out[id] = {
				hiddenAtSeq,
				hiddenAtMs,
				...(hiddenAtMessageId ? { hiddenAtMessageId } : {})
			};
		}
		return out;
	} catch {
		return {};
	}
}

function writeClosedDms(orgId: string, viewerId: string, map: ClosedDmMap): void {
	if (typeof window === 'undefined') return;
	ensureCallerScope();
	try {
		const key = storageKey(orgId, viewerId);
		if (Object.keys(map).length === 0) window.localStorage.removeItem(key);
		else window.localStorage.setItem(key, JSON.stringify(map));
	} catch {
		/* Ignore private-mode / quota failures. */
	}
}

/** Computes a DM's current activity watermark from summary fields and loaded messages. */
export function conversationWatermark(
	conversation: Conversation,
	messages: readonly ChatMessage[]
): ClosedDmWatermark {
	const seq =
		typeof conversation.last_seq === 'number' && Number.isFinite(conversation.last_seq)
			? conversation.last_seq
			: 0;
	let lastMessageMs = conversation.last_message_at
		? Date.parse(conversation.last_message_at) || 0
		: 0;
	let lastMessageId = conversation.last_message_id;
	for (const m of messages) {
		if (m.conversation_id !== conversation.id) continue;
		const t = Date.parse(m.created_at) || 0;
		if (t > lastMessageMs) {
			lastMessageMs = t;
			lastMessageId = m.id;
		} else if (t === lastMessageMs && !lastMessageId) {
			lastMessageId = m.id;
		}
	}
	return { seq, lastMessageMs, ...(lastMessageId ? { lastMessageId } : {}) };
}

/** Auto-reopens a closed DM when a newer sequence or message arrives after it was hidden. */
export function shouldAutoReopenClosedDm(
	entry: ClosedDmEntry,
	current: ClosedDmWatermark
): boolean {
	if (current.seq > entry.hiddenAtSeq) return true;
	if (current.lastMessageId && entry.hiddenAtMessageId) {
		if (current.lastMessageId === entry.hiddenAtMessageId) return false;
		return current.lastMessageMs >= entry.hiddenAtMs;
	}
	if (current.lastMessageMs > entry.hiddenAtMs) return true;
	return false;
}

export function readClosedDms(orgId: string, viewerId: string): ClosedDmMap {
	if (typeof window === 'undefined' || !orgId || !viewerId) return {};
	ensureCallerScope();
	try {
		return parseClosedDmsJson(window.localStorage.getItem(storageKey(orgId, viewerId)));
	} catch {
		return {};
	}
}

export function closeDmLocal(
	orgId: string,
	viewerId: string,
	conversationId: string,
	watermark: ClosedDmWatermark
): ClosedDmMap {
	const next: ClosedDmMap = {
		...readClosedDms(orgId, viewerId),
		[conversationId]: {
			hiddenAtSeq: watermark.seq,
			hiddenAtMs: watermark.lastMessageMs,
			...(watermark.lastMessageId ? { hiddenAtMessageId: watermark.lastMessageId } : {})
		}
	};
	writeClosedDms(orgId, viewerId, next);
	return next;
}

export function reopenDmLocal(
	orgId: string,
	viewerId: string,
	conversationId: string
): ClosedDmMap {
	const current = readClosedDms(orgId, viewerId);
	if (!(conversationId in current)) return current;
	const next = { ...current };
	delete next[conversationId];
	writeClosedDms(orgId, viewerId, next);
	return next;
}

/** Reconciles persisted hidden DMs against live watermarks, auto-reopening any with newer activity. */
export function reconcileClosedDms(
	orgId: string,
	viewerId: string,
	conversations: readonly Conversation[],
	messages: readonly ChatMessage[]
): ClosedDmMap {
	const stored = readClosedDms(orgId, viewerId);
	const ids = Object.keys(stored);
	if (!ids.length) return stored;
	const byId = new Map(conversations.map((c) => [c.id, c]));
	let changed = false;
	const next: ClosedDmMap = {};
	for (const id of ids) {
		const entry = stored[id];
		const conv = byId.get(id);
		if (!conv) {
			next[id] = entry;
			continue;
		}
		if (shouldAutoReopenClosedDm(entry, conversationWatermark(conv, messages))) {
			changed = true;
			continue;
		}
		next[id] = entry;
	}
	if (changed) writeClosedDms(orgId, viewerId, next);
	return next;
}

/** Clears all caller-scoped closed-DM state on sign-out or account switch. */
export function clearClosedDms(): void {
	if (typeof window === 'undefined') return;
	try {
		const toRemove: string[] = [];
		for (let i = 0; i < window.localStorage.length; i++) {
			const key = window.localStorage.key(i);
			if (key && key.startsWith(CLOSED_DMS_PREFIX)) toRemove.push(key);
		}
		for (const key of toRemove) window.localStorage.removeItem(key);
	} catch {
		/* Ignore storage unavailability during sign-out teardown. */
	}
}

appSession.onSessionEnded(() => clearClosedDms());
