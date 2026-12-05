import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatMessage, Conversation } from './types';

let mockCallerScope: string | undefined = 'user-1';
const sessionEndListeners = new Set<() => void>();

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		get callerScope() {
			return mockCallerScope;
		},
		onSessionEnded: (listener: () => void) => {
			sessionEndListeners.add(listener);
			return () => sessionEndListeners.delete(listener);
		}
	}
}));

const {
	clearClosedDms,
	closeDmLocal,
	conversationWatermark,
	readClosedDms,
	reconcileClosedDms,
	reopenDmLocal,
	shouldAutoReopenClosedDm
} = await import('./closed-dms');

function createStorage() {
	const map = new Map<string, string>();
	return {
		get length() {
			return map.size;
		},
		key: (index: number) => [...map.keys()][index] ?? null,
		getItem: (key: string) => map.get(key) ?? null,
		setItem: (key: string, value: string) => {
			map.set(key, value);
		},
		removeItem: (key: string) => {
			map.delete(key);
		},
		clear: () => map.clear()
	} satisfies Storage;
}

const dm = (overrides: Partial<Conversation> = {}): Conversation => ({
	id: 'c-dm-sam',
	kind: 'dm',
	members: ['owner', 'sam'],
	created_at: '2026-12-01T10:00:00Z',
	...overrides
});

const msg = (overrides: Partial<ChatMessage> = {}): ChatMessage => ({
	id: 'm-1',
	conversation_id: 'c-dm-sam',
	from: 'sam',
	kind: 'msg',
	body: 'Hello',
	created_at: '2026-12-01T11:00:00Z',
	...overrides
});

describe('closed-dms device storage', () => {
	let storage: Storage;

	beforeEach(() => {
		mockCallerScope = 'user-1';
		storage = createStorage();
		vi.stubGlobal('window', { localStorage: storage });
	});

	afterEach(() => {
		clearClosedDms();
		vi.unstubAllGlobals();
	});

	it('persists closed DMs per org/viewer and reopens explicitly', () => {
		const c = dm({ last_seq: 12 });
		closeDmLocal('org-a', 'owner', c.id, conversationWatermark(c, [msg()]));
		expect(readClosedDms('org-a', 'owner')).toEqual({
			'c-dm-sam': {
				hiddenAtSeq: 12,
				hiddenAtMs: Date.parse('2026-12-01T11:00:00Z'),
				hiddenAtMessageId: 'm-1'
			}
		});
		expect(readClosedDms('org-b', 'owner')).toEqual({});

		reopenDmLocal('org-a', 'owner', c.id);
		expect(readClosedDms('org-a', 'owner')).toEqual({});
	});

	it('auto-reopens when last_seq > hidden_at_seq or a newer message arrives', () => {
		const initial = dm({
			last_seq: 5,
			last_message_at: '2026-12-01T11:00:00Z',
			last_message_id: 'm-1'
		});
		closeDmLocal('org-a', 'owner', initial.id, conversationWatermark(initial, []));

		// Unchanged watermark stays closed.
		expect(reconcileClosedDms('org-a', 'owner', [initial], [])).toHaveProperty('c-dm-sam');

		// Higher last_seq reopens and prunes storage.
		const advancedSeq = dm({
			last_seq: 6,
			last_message_at: '2026-12-01T11:00:00Z',
			last_message_id: 'm-1'
		});
		expect(reconcileClosedDms('org-a', 'owner', [advancedSeq], [])).toEqual({});
		expect(readClosedDms('org-a', 'owner')).toEqual({});

		// Newer message timestamp reopens even when last_seq is absent.
		const noSeq = dm();
		closeDmLocal('org-a', 'owner', noSeq.id, conversationWatermark(noSeq, [msg()]));
		const newerMsg = msg({ id: 'm-2', created_at: '2026-12-01T11:05:00Z' });
		expect(reconcileClosedDms('org-a', 'owner', [noSeq], [msg(), newerMsg])).toEqual({});
	});

	it('reopens when a different message arrives at the same millisecond', () => {
		const at = Date.parse('2026-12-01T11:00:00Z');
		expect(
			shouldAutoReopenClosedDm(
				{ hiddenAtSeq: 0, hiddenAtMs: at, hiddenAtMessageId: 'm-1' },
				{ seq: 0, lastMessageMs: at, lastMessageId: 'm-2' }
			)
		).toBe(true);
		expect(
			shouldAutoReopenClosedDm(
				{ hiddenAtSeq: 0, hiddenAtMs: at, hiddenAtMessageId: 'm-1' },
				{ seq: 0, lastMessageMs: at + 5_000, lastMessageId: 'm-1' }
			)
		).toBe(false);
	});

	it('clears stored closed DMs when caller scope changes or session ends', () => {
		closeDmLocal('org-a', 'owner', 'c-dm-sam', { seq: 1, lastMessageMs: 100 });
		expect(readClosedDms('org-a', 'owner')).toHaveProperty('c-dm-sam');

		mockCallerScope = 'user-2';
		expect(readClosedDms('org-a', 'owner')).toEqual({});

		closeDmLocal('org-a', 'owner', 'c-dm-sam', { seq: 2, lastMessageMs: 200 });
		expect(readClosedDms('org-a', 'owner')).toHaveProperty('c-dm-sam');
		for (const listener of sessionEndListeners) listener();
		expect(readClosedDms('org-a', 'owner')).toEqual({});
	});
});
