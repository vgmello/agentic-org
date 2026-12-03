import { describe, expect, it, vi } from 'vitest';
import { unwrapGatewayResult } from '$lib/platform/http/gateway-errors';
import { createTaskCostRead, decodeTaskCost } from './http-api-cost';

// A `CostQueryResult` as serde writes it (crates/org-proto/src/costs/ledger.rs).
const RUST_RESULT = {
	time_zone: 'UTC',
	scoped_to_projects: false,
	summary: {
		known_cost_micro_usd: 1_250_000,
		known_tokens: null,
		input_tokens: 10,
		output_tokens: 5,
		cache_read_tokens: null,
		cache_write_tokens: null,
		reasoning_tokens: null,
		record_count: 7,
		unpriced_records: 2,
		incomplete_records: 0,
		includes_estimates: false,
		includes_api_equivalent: true,
		incomplete_streams: 0
	},
	breakdown: []
};

describe('task cost read', () => {
	it('POSTs a task-scoped costs/query with the caller signal and decodes the summary', async () => {
		const submit = vi.fn().mockResolvedValue({ status: 200, body: { result: RUST_RESULT } });
		const controller = new AbortController();
		const cost = await createTaskCostRead({ submit }, unwrapGatewayResult)(
			'org 1',
			'task-1',
			controller.signal
		);
		expect(submit).toHaveBeenCalledWith(
			'/api/v1/organizations/org%201/costs/query',
			{ scope_kind: 'task', task_id: 'task-1' },
			controller.signal
		);
		expect(cost).toEqual({
			scope: 'amounts',
			amounts: {
				knownCostMicroUsd: 1_250_000,
				knownTokens: null,
				records: 7,
				unpricedRecords: 2,
				includesApiEquivalent: true,
				byAgent: [],
				budget: null
			},
			rights: { set: false, raise: false, stop: false }
		});
	});

	it('notes incomplete usage', () => {
		const cost = decodeTaskCost({ summary: { ...RUST_RESULT.summary, incomplete_streams: 1 } });
		expect(cost.scope === 'amounts' && cost.amounts.incompleteReason).toBeTruthy();
	});

	it('rejects a summary that does not match the Rust type', () => {
		expect(() => decodeTaskCost({})).toThrowError(expect.objectContaining({ code: 'unavailable' }));
		expect(() =>
			decodeTaskCost({ summary: { ...RUST_RESULT.summary, record_count: 'seven' } })
		).toThrowError(expect.objectContaining({ code: 'unavailable' }));
	});

	it('treats a not_authorized refusal as no cost view, not an error', async () => {
		const submit = vi.fn().mockResolvedValue({
			status: 403,
			body: { error: { code: 'not_authorized', message: 'anything' } }
		});
		await expect(
			createTaskCostRead({ submit }, unwrapGatewayResult)('org-1', 'task-1')
		).resolves.toEqual({
			scope: 'state',
			budget: null
		});
	});

	it('maps any other refusal by its structured code', async () => {
		const submit = vi.fn().mockResolvedValue({
			status: 409,
			body: { error: { code: 'conflict', message: 'not_authorized' } }
		});
		await expect(
			createTaskCostRead({ submit }, unwrapGatewayResult)('org-1', 'task-1')
		).rejects.toMatchObject({
			code: 'conflict'
		});
	});

	it('rethrows an abort and maps any other transport failure to unavailable', async () => {
		const controller = new AbortController();
		controller.abort();
		const aborted = new DOMException('aborted', 'AbortError');
		await expect(
			createTaskCostRead({ submit: vi.fn().mockRejectedValue(aborted) }, unwrapGatewayResult)(
				'o',
				't',
				controller.signal
			)
		).rejects.toBe(aborted);
		await expect(
			createTaskCostRead(
				{ submit: vi.fn().mockRejectedValue(new Error('x')) },
				unwrapGatewayResult
			)('o', 't')
		).rejects.toMatchObject({ code: 'unavailable' });
	});
});
