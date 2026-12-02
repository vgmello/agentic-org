import { describe, expect, it, vi } from 'vitest';
import { openLive } from './live-subscription';

function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (reason?: unknown) => void;
	const promise = new Promise<T>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}

describe('openLive', () => {
	it('stops a subscription that resolves after cleanup and skips onSubscribed', async () => {
		const pending = deferred<() => void>();
		let signal: AbortSignal | undefined;
		const onSubscribed = vi.fn();
		const cleanup = openLive((s) => ((signal = s), pending.promise), onSubscribed);
		cleanup();
		expect(signal?.aborted).toBe(true);
		const unsubscribe = vi.fn();
		pending.resolve(unsubscribe);
		await pending.promise;
		await Promise.resolve();
		expect(unsubscribe).toHaveBeenCalledOnce();
		expect(onSubscribed).not.toHaveBeenCalled();
	});

	it('reports a failure only while open, and cleanup stops a live subscription once', async () => {
		const failed = deferred<() => void>();
		const onFailed = vi.fn();
		openLive(() => failed.promise, undefined, onFailed)();
		failed.reject(new Error('down'));
		await failed.promise.catch(() => undefined);
		await Promise.resolve();
		expect(onFailed).not.toHaveBeenCalled();

		const unsubscribe = vi.fn();
		const onSubscribed = vi.fn();
		const cleanup = openLive(() => Promise.resolve(unsubscribe), onSubscribed);
		await Promise.resolve();
		await Promise.resolve();
		expect(onSubscribed).toHaveBeenCalledOnce();
		cleanup();
		cleanup();
		expect(unsubscribe).toHaveBeenCalledOnce();
	});
});
