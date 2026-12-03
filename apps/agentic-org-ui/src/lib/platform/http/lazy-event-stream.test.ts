import { describe, expect, it, vi } from 'vitest';
import { createLazyEventStreamClient } from './lazy-event-stream';

const scope = {
	kind: 'organization',
	instance_id: '01M72N8MG00000000000000001',
	org_id: '01M72N8MG00000000000000003'
} as const;

describe('createLazyEventStreamClient', () => {
	it('opens no stream when closed before the transport loads', async () => {
		const fetch = vi.fn<typeof globalThis.fetch>();
		const client = createLazyEventStreamClient({ origin: 'http://localhost', fetch });
		const handle = client.open({
			subscriptions: [{ scope, feed: 'organization' }],
			authless: true
		});
		handle.close();
		await expect(handle.closed).resolves.toMatchObject({ reason: 'aborted' });
		expect(fetch).not.toHaveBeenCalled();
		expect(handle.cursor(scope, 'organization')).toBeUndefined();
	});

	it('retries the transport import on the next open after a failed load', async () => {
		let loads = 0;
		vi.resetModules();
		vi.doMock('./events', async (importOriginal) => {
			loads += 1;
			if (loads === 1) throw new Error('chunk load failed');
			return importOriginal();
		});
		try {
			const { createLazyEventStreamClient: create } = await import('./lazy-event-stream');
			const fetch = vi.fn<typeof globalThis.fetch>(
				(_url, init) =>
					new Promise((_resolve, reject) =>
						init?.signal?.addEventListener('abort', () => reject(init.signal?.reason))
					)
			);
			const client = create({ origin: 'http://localhost', fetch });
			const request = { subscriptions: [{ scope, feed: 'organization' as const }], authless: true };

			await expect(client.open(request).closed).rejects.toThrow();
			expect(fetch).not.toHaveBeenCalled();
			expect(loads).toBe(1);

			const retry = client.open(request);
			await vi.waitFor(() => expect(fetch).toHaveBeenCalledOnce());
			expect(loads).toBe(2);
			retry.close();
			await expect(retry.closed).resolves.toMatchObject({ reason: 'aborted' });
		} finally {
			vi.doUnmock('./events');
			vi.resetModules();
		}
	});

	it('opens the stream once the transport loads and closes it', async () => {
		const fetch = vi.fn<typeof globalThis.fetch>(
			(_url, init) =>
				new Promise((_resolve, reject) =>
					init?.signal?.addEventListener('abort', () => reject(init.signal?.reason))
				)
		);
		const client = createLazyEventStreamClient({ origin: 'http://localhost', fetch });
		const handle = client.open({
			subscriptions: [{ scope, feed: 'organization' }],
			authless: true
		});
		await vi.waitFor(() => expect(fetch).toHaveBeenCalledOnce());
		handle.close();
		await expect(handle.closed).resolves.toMatchObject({ reason: 'aborted' });
	});
});
