import { afterEach, expect, it, vi } from 'vitest';
import { createJsonHttp } from './json-http';

afterEach(() => {
	vi.useRealTimers();
});

it.each([403, 404])('retains the observed %i refusal when the body times out', async (status) => {
	vi.useFakeTimers();
	const cancel = vi.fn();
	const http = createJsonHttp({
		origin: 'http://localhost:4173',
		timeoutMs: 25,
		maxRequestBytes: 100,
		maxResponseBytes: 100,
		fetch: async () =>
			new Response(new ReadableStream({ cancel }), {
				status,
				headers: { 'Content-Type': 'application/json' }
			})
	});
	const pending = http({
		path: '/api/v1/test-only',
		method: 'GET',
		proof: 'opaque-proof',
		retainRefusalOnCancel: true
	}).catch((error: unknown) => error);
	await vi.advanceTimersByTimeAsync(25);
	expect(await pending).toEqual({ status, body: undefined });
	expect(cancel).toHaveBeenCalledOnce();
});
