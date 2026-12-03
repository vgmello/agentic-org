import { describe, expect, it, vi } from 'vitest';
import { createSetupReaders, decodeBindings } from './setup-readers';

const ORG = '/api/v1/organizations/org-1';

function readers(body: unknown, status = 200) {
	const read = vi.fn(async (...args: [string, AbortSignal?]) => ({ status, body, args }));
	return { read, ...createSetupReaders({ read }) };
}

const bindingRow = {
	binding: { office_id: 'off-1', connection_id: 'conn-1', revision: 2 },
	state: { status: 'ready', stale: false },
	models: [{ model_id: 'sonnet' }, { model_id: 'opus' }]
};

describe('setup readers', () => {
	it('reads connections and drops rows without an id', async () => {
		const r = readers({
			result: {
				connections: [{ id: 'conn-1', name: 'Claude', runtime_driver: 'claude' }, { name: 'x' }]
			}
		});
		const out = await r.readConnections('org-1');
		expect(out).toEqual([{ id: 'conn-1', name: 'Claude', runtimeDriver: 'claude', enabled: true }]);
		expect(r.read.mock.calls[0][0]).toBe(`${ORG}/provider-connections`);
	});

	it('reads profiles and answers [] on a non-200', async () => {
		expect(
			await readers({
				result: { profiles: [{ id: 'p1', name: 'P', connection_ids: ['conn-1'] }, 7] }
			}).readProfiles('org-1')
		).toEqual([{ id: 'p1', name: 'P', connectionIds: ['conn-1'], archived: false }]);
		expect(await readers({}, 500).readProfiles('org-1')).toEqual([]);
	});

	it('reads bindings with office state and discovered models', async () => {
		const r = readers({ result: { bindings: [bindingRow] } });
		expect(await r.readBindings('org-1')).toEqual([
			{
				officeId: 'off-1',
				connectionId: 'conn-1',
				status: 'ready',
				stale: false,
				modelIds: ['sonnet', 'opus']
			}
		]);
		expect(r.read.mock.calls[0][0]).toBe(`${ORG}/provider-connections/bindings`);
	});

	it('drops a malformed binding row and keeps the rest', () => {
		const out = decodeBindings({
			bindings: [{ binding: { office_id: 'off-1' }, models: [] }, 'junk', bindingRow]
		});
		expect(out.map((b) => b.connectionId)).toEqual(['conn-1']);
	});

	it('passes the abort signal down and answers [] once aborted', async () => {
		const ctrl = new AbortController();
		const read = vi.fn(async (_path: string, signal?: AbortSignal) => {
			if (signal?.aborted) throw new DOMException('aborted', 'AbortError');
			return { status: 200, body: { result: { bindings: [bindingRow] } } };
		});
		const { readBindings } = createSetupReaders({ read });
		ctrl.abort();
		expect(await readBindings('org-1', ctrl.signal)).toEqual([]);
		expect(read.mock.calls[0][1]).toBe(ctrl.signal);
	});
});
