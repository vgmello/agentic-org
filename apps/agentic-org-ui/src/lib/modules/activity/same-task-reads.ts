/**
 * Reads started in the same task under one key share a single underlying read. The shared read is
 * aborted only once every caller has aborted; each caller still rejects as soon as its own signal does.
 */
export function createSameTaskReads<T, Caller extends { signal?: AbortSignal }>() {
	const batches = new Map<
		string,
		{ callers: Caller[]; lifetime: AbortController; result: Promise<T> }
	>();
	return (
		key: string,
		caller: Caller,
		start: (signal: AbortSignal, callers: readonly Caller[]) => Promise<T>
	): Promise<T> => {
		const { signal } = caller;
		signal?.throwIfAborted();
		let batch = batches.get(key);
		// A read every earlier caller already abandoned is not joined.
		if (!batch || batch.lifetime.signal.aborted) {
			const callers: Caller[] = [];
			const lifetime = new AbortController();
			const started = { callers, lifetime, result: start(lifetime.signal, callers) };
			batches.set(key, started);
			queueMicrotask(() => batches.get(key) === started && batches.delete(key));
			batch = started;
		}
		const { callers, lifetime, result } = batch;
		callers.push(caller);
		if (!signal) return result;
		const own = Promise.withResolvers<T>();
		const abort = () => {
			own.reject(signal.reason);
			if (callers.every((other) => other.signal?.aborted)) lifetime.abort(signal.reason);
		};
		signal.addEventListener('abort', abort, { once: true });
		result.then(own.resolve, own.reject).finally(() => signal.removeEventListener('abort', abort));
		return own.promise;
	};
}
