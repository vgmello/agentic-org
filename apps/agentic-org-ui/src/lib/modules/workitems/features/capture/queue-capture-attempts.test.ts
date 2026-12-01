import { describe, expect, it, vi } from 'vitest';
import { createQueueCaptureAttempts } from './queue-capture-attempts';

describe('queue capture attempts', () => {
	it('retains the same draft and has one owner per queue until the lease settles', () => {
		const attempts = createQueueCaptureAttempts(() => ({ organizationId: 'org', generation: 1 }));
		const draft = { clearFiles: vi.fn() };
		const lease = attempts.hold('org', null, draft)!;

		expect(attempts.get('org', null)).toBe(draft);
		expect(attempts.get('org', 'project')).toBeUndefined();
		expect(attempts.hold('org', null, { clearFiles: vi.fn() })).toBeUndefined();
		expect(lease.owns()).toBe(true);
		const replay = attempts.hold('org', null, draft)!;
		lease.release();
		expect(lease.owns()).toBe(false);
		expect(replay.owns()).toBe(true);
		replay.release();
		expect(attempts.get('org', null)).toBeUndefined();
		expect(draft.clearFiles).not.toHaveBeenCalled();
	});

	it('purges departed organizations and callers, and fences their late leases', () => {
		let realm = { organizationId: 'first', generation: 1 };
		const attempts = createQueueCaptureAttempts(() => realm);
		const first = { clearFiles: vi.fn() };
		const firstLease = attempts.hold('first', null, first)!;
		realm = { organizationId: 'second', generation: 1 };
		attempts.sync();
		realm = { organizationId: 'first', generation: 1 };
		expect(attempts.get('first', null)).toBeUndefined();
		expect(first.clearFiles).toHaveBeenCalledOnce();
		expect(firstLease.owns()).toBe(false);

		const oldCaller = { clearFiles: vi.fn() };
		const oldCallerLease = attempts.hold('first', null, oldCaller)!;
		realm = { organizationId: 'first', generation: 2 };
		const current = { clearFiles: vi.fn() };
		attempts.hold('first', null, current);
		oldCallerLease.release();
		expect(oldCaller.clearFiles).toHaveBeenCalledOnce();
		expect(attempts.get('first', null)).toBe(current);
		expect(current.clearFiles).not.toHaveBeenCalled();
	});
});
