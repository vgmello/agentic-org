import { afterEach, expect, test, vi } from 'vitest';
import { workItemsApi } from '../../api';
import type { TaskRow } from '../../types';
import { scheduleSimilarSearch } from './capture-helpers';

vi.mock('../../api', () => ({ workItemsApi: { similar: vi.fn() } }));

afterEach(() => {
	vi.useRealTimers();
	vi.clearAllMocks();
});

test('ignores an older similar-item response after a new search replaces it', async () => {
	vi.useFakeTimers();
	const previousResponse = Promise.withResolvers<TaskRow[]>();
	const currentResponse = Promise.withResolvers<TaskRow[]>();
	const similar = vi.mocked(workItemsApi.similar);
	similar
		.mockReturnValueOnce(previousResponse.promise)
		.mockReturnValueOnce(currentResponse.promise);
	const query = { type: 'bug' as const, projectId: null, teamId: null };
	const showPrevious = vi.fn();
	const showCurrent = vi.fn();

	const stopPrevious = scheduleSimilarSearch('org-a', { ...query, text: 'checkout' }, showPrevious);
	await vi.advanceTimersByTimeAsync(180);
	const previousSignal = similar.mock.calls[0][2];
	expect(previousSignal?.aborted).toBe(false);
	stopPrevious();

	const stopCurrent = scheduleSimilarSearch('org-a', { ...query, text: 'search' }, showCurrent);
	await vi.advanceTimersByTimeAsync(180);
	currentResponse.resolve([]);
	await currentResponse.promise;

	expect(showCurrent).toHaveBeenCalledOnce();
	expect(previousSignal?.aborted).toBe(true);
	previousResponse.resolve([]);
	await previousResponse.promise;
	expect(showPrevious).not.toHaveBeenCalled();
	stopCurrent();
});
