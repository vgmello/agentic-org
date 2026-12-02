import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CaptureDraft } from './capture-draft.svelte';

const component = vi.hoisted(() => ({
	contexts: new Map<unknown, unknown>(),
	destroyers: [] as (() => void)[]
}));
const ended = vi.hoisted(() => new Set<(caller: string | undefined) => void>());

vi.mock('svelte', async (importOriginal) => ({
	...(await importOriginal<typeof import('svelte')>()),
	setContext: <T>(key: unknown, value: T) => {
		component.contexts.set(key, value);
		return value;
	},
	getContext: (key: unknown) => component.contexts.get(key),
	onDestroy: (fn: () => void) => {
		component.destroyers.push(fn);
	}
}));

vi.mock('$lib/platform/auth/app-session.svelte', () => ({
	appSession: {
		sessionGeneration: 1,
		onSessionEnded(listener: (caller: string | undefined) => void) {
			ended.add(listener);
			return () => ended.delete(listener);
		}
	}
}));

import {
	provideWorkCaptureAttempts,
	reserveCaptureWrite,
	useWorkCaptureAttempts
} from './queue-capture-context';

const draft = () =>
	({
		type: 'bug',
		clearFiles: vi.fn(),
		preserveChecklist: vi.fn(),
		completeWhileAway: vi.fn()
	}) as unknown as CaptureDraft & {
		clearFiles: ReturnType<typeof vi.fn>;
		preserveChecklist: ReturnType<typeof vi.fn>;
		completeWhileAway: ReturnType<typeof vi.fn>;
	};

beforeEach(() => {
	component.contexts.clear();
	component.destroyers.length = 0;
	ended.clear();
});

describe('provideWorkCaptureAttempts', () => {
	it('clears parked capture drafts and their files when the session ends', () => {
		const attempts = provideWorkCaptureAttempts(() => 'org-1');
		expect(useWorkCaptureAttempts()).toBe(attempts);
		const parked = draft();
		attempts.hold('org-1', 'project-1', parked);

		for (const listener of [...ended]) listener(undefined);

		expect(parked.clearFiles).toHaveBeenCalledOnce();
		expect(attempts.get('org-1', 'project-1')).toBeUndefined();
	});

	it('stops listening for session end and clears on unmount', () => {
		const attempts = provideWorkCaptureAttempts(() => 'org-1');
		const parked = draft();
		attempts.hold('org-1', null, parked);

		for (const destroy of component.destroyers) destroy();

		expect(ended.size).toBe(0);
		expect(parked.clearFiles).toHaveBeenCalledOnce();
		expect(attempts.contains(parked)).toBe(false);
	});
});

describe('reserveCaptureWrite', () => {
	it('stops a parked save owning its draft once the session ends', () => {
		const attempts = provideWorkCaptureAttempts(() => 'org-1');
		const owner = draft();
		let attached = true;
		const write = reserveCaptureWrite(owner, 'org-1', 'project-1', () => attached, attempts)!;
		expect(write.current()).toBe(true);

		for (const listener of [...ended]) listener(undefined);
		attached = false;

		expect(write.current()).toBe(false);
		expect(write.saved('T-1 saved.')).toBe(false);
		expect(owner.completeWhileAway).toHaveBeenCalledExactlyOnceWith('T-1 saved.');
	});

	it('reports the created item before checklist recovery takes over the dialog', () => {
		const oncreated = vi.fn();
		const owner = draft();
		const write = reserveCaptureWrite(owner, 'org-1', undefined, () => true, undefined, oncreated)!;
		const created = { id: 'work-7', ref: 'BUG-7', state: 'applied' };

		expect(write.preserveChecklist(created, { steps: [] })).toBe(false);
		expect(oncreated).not.toHaveBeenCalled();

		expect(write.preserveChecklist(created, { steps: ['Repro'] })).toBe(true);
		expect(oncreated).toHaveBeenCalledExactlyOnceWith({ id: 'work-7', ref: 'BUG-7', type: 'bug' });
		expect(owner.preserveChecklist).toHaveBeenCalledExactlyOnceWith('BUG-7', { steps: ['Repro'] });
	});
});
