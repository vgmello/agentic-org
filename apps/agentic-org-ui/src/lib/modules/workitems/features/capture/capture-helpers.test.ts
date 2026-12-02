import { afterEach, expect, test, vi } from 'vitest';
import { ChecklistWriteRefusal } from '../../checklist-write-refusal';
import { workItemsApi } from '../../api';
import type { TaskRow } from '../../types';
import { buildCapturePayload, persistDraftSteps, scheduleSimilarSearch } from './capture-helpers';

vi.mock('../../api', () => ({ workItemsApi: { similar: vi.fn(), addSteps: vi.fn() } }));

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

test('stops issuing checklist writes once the original capture leaves', async () => {
	const addSteps = vi.mocked(workItemsApi.addSteps);
	const response = Promise.withResolvers<void>();
	addSteps.mockReturnValueOnce(response.promise);
	let attached = true;
	const progress = persistDraftSteps('org-a', 'task-a', ['sent', 'unsent'], () => attached);
	attached = false;
	response.resolve();
	await expect(progress).resolves.toEqual({ steps: ['unsent'] });
	expect(addSteps).toHaveBeenCalledExactlyOnceWith('org-a', 'task-a', ['sent']);
});

test('excludes the acknowledged prefix and separates an unknown write from its unsent suffix', async () => {
	const addSteps = vi.mocked(workItemsApi.addSteps);
	addSteps.mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error('response lost'));
	await expect(persistDraftSteps('org-a', 'task-a', ['ack', 'unknown', 'unsent'])).resolves.toEqual(
		{
			unconfirmedStep: 'unknown',
			steps: ['unsent']
		}
	);
	expect(addSteps.mock.calls).toEqual([
		['org-a', 'task-a', ['ack']],
		['org-a', 'task-a', ['unknown']]
	]);
});

test('keeps a rejected step and its reason alongside any unsent steps', async () => {
	const addSteps = vi.mocked(workItemsApi.addSteps);
	addSteps
		.mockResolvedValueOnce(undefined)
		.mockRejectedValueOnce(new ChecklistWriteRefusal('too_large', 'Use 200 characters or fewer.'));
	await expect(
		persistDraftSteps('org-a', 'task-a', ['ack', 'rejected', 'unsent'])
	).resolves.toEqual({
		rejectedStep: { text: 'rejected', reason: 'Use 200 characters or fewer.' },
		steps: ['unsent']
	});
	expect(addSteps).toHaveBeenCalledTimes(2);
});

test('sends typed labels lowercased and deduplicated in the create payload', () => {
	const payload = buildCapturePayload({
		operationId: 'op-1',
		type: 'task',
		title: 'Route a turn',
		description: '',
		whatHappened: '',
		expected: '',
		steps: '',
		environment: '',
		chosenProjectId: '',
		effectiveTeamId: 'team-1',
		assignedTeamId: '',
		assigneeId: '',
		priority: 'normal',
		severity: null,
		labels: ' Backend, effort:high backend,,'
	});
	expect(payload.labels).toEqual(['backend', 'effort:high']);
});
