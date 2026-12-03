import type { Scope } from './wire';
import type {
	EventStreamClientOptions,
	EventStreamHandle,
	EventStreamOpenRequest,
	EventStreamResult,
	Feed
} from './events';

/**
 * `createEventStreamClient` with the SSE transport loaded on the first `open`, so first paint (onboarding, sign-in)
 * never ships it. A handle closed before the transport loads resolves `aborted` without opening a stream.
 */
export function createLazyEventStreamClient(options: EventStreamClientOptions) {
	let client: Promise<{ open(request: EventStreamOpenRequest): EventStreamHandle }> | undefined;
	return Object.freeze({
		open(request: EventStreamOpenRequest): EventStreamHandle {
			// A failed load (e.g. offline after a deploy) is retried on the next open, not cached.
			client ??= import('./events').then(
				(m) => m.createEventStreamClient(options),
				(error: unknown) => {
					client = undefined;
					throw error;
				}
			);
			let inner: EventStreamHandle | undefined;
			let closed = false;
			return Object.freeze({
				closed: client.then((c): Promise<EventStreamResult> | EventStreamResult => {
					if (closed) return { reason: 'aborted', cursors: new Map() };
					inner = c.open(request);
					return inner.closed;
				}),
				close() {
					closed = true;
					inner?.close();
				},
				cursor: (scope: Scope, feed: Feed) => inner?.cursor(scope, feed)
			});
		}
	});
}
