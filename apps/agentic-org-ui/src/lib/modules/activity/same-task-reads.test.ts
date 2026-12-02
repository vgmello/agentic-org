import { describe, expect, it } from 'vitest';
import { createSameTaskReads } from './same-task-reads';

describe('createSameTaskReads', () => {
	it('aborts the shared read once every caller aborts and never joins an abandoned read', async () => {
		const join = createSameTaskReads<string, { signal?: AbortSignal }>();
		const shared: AbortSignal[] = [];
		const start = (signal: AbortSignal) => {
			shared.push(signal);
			return new Promise<string>((resolve, reject) => {
				signal.addEventListener('abort', () => reject(signal.reason));
				setTimeout(() => resolve('rows'));
			});
		};
		const first = new AbortController();
		const second = new AbortController();
		const firstRead = join('key', { signal: first.signal }, start);
		const secondRead = join('key', { signal: second.signal }, start);
		first.abort();
		await expect(firstRead).rejects.toThrow();
		expect(shared).toHaveLength(1);
		expect(shared[0].aborted).toBe(false);
		await expect(secondRead).resolves.toBe('rows');

		const third = new AbortController();
		const thirdRead = join('key', { signal: third.signal }, start);
		third.abort();
		const fresh = join('key', {}, start);
		expect(shared).toHaveLength(3);
		expect(shared[1].aborted).toBe(true);
		await expect(thirdRead).rejects.toThrow();
		await expect(fresh).resolves.toBe('rows');
	});
});
