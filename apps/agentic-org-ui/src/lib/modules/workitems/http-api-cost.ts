import { toAppError, type AppError } from '$lib/proto';
import { asBool, asNum, asRec } from '$lib/platform/http/decode';
import {
	unwrapGatewayResult,
	type GatewayHttpTransport,
	type GatewayReply
} from '$lib/platform/http/gateway-errors';
import { orgBase } from './http-api-transport';
import type { TaskCost } from './types';

const FALLBACK = 'The task cost could not be loaded.';

function unreadable(): AppError {
	return {
		source: 'api',
		code: 'unavailable',
		message: 'The task cost response could not be read.'
	};
}

/** A `u64 | null` of the Rust `CostSummaryView`: absent or null is `null`; anything else non-numeric is unreadable. */
function optionalCount(value: unknown): number | null {
	if (value === undefined || value === null) return null;
	const n = asNum(value);
	if (n === undefined || n < 0) throw unreadable();
	return n;
}

function requiredCount(value: unknown): number {
	const n = asNum(value);
	if (n === undefined || n < 0) throw unreadable();
	return n;
}

/**
 * Decodes `CostQueryResult.summary` (`crates/org-proto/src/costs/ledger.rs`, `CostSummaryView`) into the
 * amounts block. The budget is not part of `cost.query`, so it stays `null` and the rights are all false: the
 * budget controls stay hidden until their own routes are wired.
 */
export function decodeTaskCost(result: Record<string, unknown>): TaskCost {
	const summary = asRec(result.summary);
	if (!summary) throw unreadable();
	const incomplete =
		requiredCount(summary.incomplete_records) + requiredCount(summary.incomplete_streams);
	return {
		scope: 'amounts',
		amounts: {
			knownCostMicroUsd: optionalCount(summary.known_cost_micro_usd),
			knownTokens: optionalCount(summary.known_tokens),
			records: requiredCount(summary.record_count),
			unpricedRecords: requiredCount(summary.unpriced_records),
			...(incomplete > 0 ? { incompleteReason: 'Some usage has not been reported yet.' } : {}),
			includesApiEquivalent: asBool(summary.includes_api_equivalent) ?? false,
			byAgent: [],
			budget: null
		},
		rights: { set: false, raise: false, stop: false }
	};
}

/**
 * `POST /api/v1/organizations/{org}/costs/query` (`apps/agentic-org-web/src/api/cost_routes.rs`) is a read: the
 * body is `CostQueryParams` with `scope_kind: "task"`, so it takes no operation ID. The signal is the caller's.
 */
export function createTaskCostRead(http: Pick<GatewayHttpTransport, 'submit'>) {
	return async function readTaskCost(
		organizationId: string,
		taskId: string,
		signal?: AbortSignal
	): Promise<TaskCost> {
		let reply: GatewayReply;
		try {
			reply = await http.submit(
				`${orgBase(organizationId)}/costs/query`,
				{ scope_kind: 'task', task_id: taskId },
				signal
			);
		} catch (err) {
			if (signal?.aborted) throw err;
			throw { source: 'api', code: 'unavailable', message: FALLBACK } satisfies AppError;
		}
		let result: Record<string, unknown>;
		try {
			result = unwrapGatewayResult(reply, FALLBACK);
		} catch (err) {
			// A plain member is refused the cost read (`accounting/access.rs`): no cost view, not an outage.
			// Decided by the structured code, never the message. The budget state is not served here, so none.
			if (toAppError(err).code === 'not_authorized') return { scope: 'state', budget: null };
			throw err;
		}
		return decodeTaskCost(result);
	};
}
