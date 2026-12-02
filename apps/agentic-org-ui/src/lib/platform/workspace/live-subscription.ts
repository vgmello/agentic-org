/**
 * Opens an asynchronous live subscription and returns its cleanup. Cleanup aborts a pending subscribe, stops one that
 * already resolved, and stops a late one as soon as it resolves; callbacks never run after cleanup.
 */
export function openLive(
	subscribe: (signal: AbortSignal) => Promise<() => void>,
	onSubscribed?: () => void,
	onFailed?: () => void
): () => void {
	const request = new AbortController();
	let stop: (() => void) | undefined;
	subscribe(request.signal).then(
		(unsubscribe) => {
			if (request.signal.aborted) return unsubscribe();
			stop = unsubscribe;
			onSubscribed?.();
		},
		() => {
			if (!request.signal.aborted) onFailed?.();
		}
	);
	return () => {
		request.abort();
		stop?.();
		stop = undefined;
	};
}
