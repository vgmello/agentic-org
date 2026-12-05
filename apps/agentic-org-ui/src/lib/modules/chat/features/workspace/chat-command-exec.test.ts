import { describe, expect, it, vi } from 'vitest';
import type { ChatContext, CommandForm, Conversation } from '$lib/modules/messaging';
import type { OrgSnapshot } from '$lib/proto';
import { createLiveCommandExecutor, executeLiveChatCommand } from './chat-command-exec';

const snapshot: OrgSnapshot = {
	position: { epoch: 1, seq: 1 },
	teams: [{ id: 'team-ui', slug: 'ui', name: 'UI', version: 1 }],
	members: [],
	projects: [{ id: 'proj-atlas', key: 'P-1', name: 'Atlas', archived: false }],
	project_teams: [{ id: 'pt-1', project_id: 'proj-atlas', team_id: 'team-ui', version: 1 }]
};

const ctx: ChatContext = {
	actor: 'you',
	orgOwner: 'you',
	surface: 'app',
	now: '2026-12-05T00:00:00Z',
	teams: [{ id: 'team-ui', name: 'UI', member_ids: ['you', 'sam'] }],
	projects: [{ id: 'proj-atlas', name: 'Atlas', team_ids: ['team-ui'] }],
	members: [
		{ id: 'you', kind: 'person', name: 'Alex Kim', handle: 'owner', owner: true },
		{ id: 'sam', kind: 'agent', name: 'Sam Okafor', handle: 'sam' },
		{ id: 'avery', kind: 'person', name: 'Avery Stone', handle: 'avery-stone' }
	]
};

const channel: Conversation = {
	id: 'c-atlas',
	kind: 'channel',
	name: 'atlas',
	members: ['you', 'sam'],
	created_at: '2026-12-05T00:00:00Z'
};

const baseForm = (command: 'task' | 'ask'): CommandForm => ({
	command,
	live: true,
	title: command,
	description: '',
	fields: [],
	submit: 'Submit',
	done: () => ''
});

describe('executeLiveChatCommand', () => {
	it('creates a real work item via workItemsApi.create for /task', async () => {
		const create = vi.fn().mockResolvedValue({ id: 'task-1', ref: 'T-A99' });
		const msg = await executeLiveChatCommand({
			form: baseForm('task'),
			values: {
				title: 'Wire composer assists',
				description: 'From #atlas',
				assignee: 'sam',
				project: 'proj-atlas',
				team: 'team-ui'
			},
			organizationId: 'org-1',
			officeRunning: true,
			conversation: channel,
			snapshot,
			ctx,
			send: vi.fn(),
			load: vi.fn(),
			tasksApi: { create }
		});
		expect(msg).toBe('Created task T-A99: "Wire composer assists"');
		expect(create).toHaveBeenCalledWith(
			'org-1',
			expect.objectContaining({
				type: 'task',
				title: 'Wire composer assists',
				description: 'From #atlas',
				projectId: 'proj-atlas',
				teamId: 'team-ui',
				assigneeId: 'sam'
			})
		);
	});

	it('dispatches a structured ask via msg.send (kind: request) and reloads', async () => {
		const send = vi.fn().mockResolvedValue({ id: 'ask-1' });
		const load = vi.fn().mockResolvedValue(undefined);
		const msg = await executeLiveChatCommand({
			form: baseForm('ask'),
			values: {
				agent: 'sam',
				question: 'Ship dark theme default?',
				options: 'Yes, ship it\nHold for review',
				blocks: 'T-A774',
				required: 'true'
			},
			organizationId: 'org-1',
			officeRunning: true,
			conversation: channel,
			snapshot,
			ctx,
			send,
			load
		});
		expect(msg).toBe('Ask sent to Sam Okafor.');
		expect(send).toHaveBeenCalledWith({
			method: 'msg.send',
			conversation_id: 'c-atlas',
			kind: 'request',
			addressed_to: 'sam',
			body: 'Ship dark theme default?',
			options: [
				{ id: 'opt-1', label: 'Yes, ship it' },
				{ id: 'opt-2', label: 'Hold for review' }
			],
			blocks: 'T-A774',
			required: true
		});
		expect(load).toHaveBeenCalledTimes(1);
	});

	it('fails closed when the office is offline or the backend rejects', async () => {
		await expect(
			executeLiveChatCommand({
				form: baseForm('task'),
				values: { title: 'Offline task', project: 'proj-atlas' },
				organizationId: 'org-1',
				officeRunning: false,
				conversation: channel,
				snapshot,
				ctx,
				send: vi.fn(),
				load: vi.fn()
			})
		).rejects.toThrow("The office isn't running.");

		const denied = vi.fn().mockRejectedValue({
			source: 'api',
			code: 'not_authorized',
			message: 'You are not allowed to create tasks here.'
		});
		await expect(
			executeLiveChatCommand({
				form: baseForm('task'),
				values: { title: 'Denied task', project: 'proj-atlas' },
				organizationId: 'org-1',
				officeRunning: true,
				conversation: channel,
				snapshot,
				ctx,
				send: vi.fn(),
				load: vi.fn(),
				tasksApi: { create: denied }
			})
		).rejects.toMatchObject({ code: 'not_authorized' });
	});

	it('rejects /ask with a single choice line or a non-agent target', async () => {
		await expect(
			executeLiveChatCommand({
				form: baseForm('ask'),
				values: { agent: 'avery', question: 'Hello?' },
				organizationId: 'org-1',
				officeRunning: true,
				conversation: channel,
				snapshot,
				ctx,
				send: vi.fn(),
				load: vi.fn()
			})
		).rejects.toThrow('Choose an active agent to ask.');

		await expect(
			executeLiveChatCommand({
				form: baseForm('ask'),
				values: { agent: 'sam', question: 'Pick one', options: 'Only one choice' },
				organizationId: 'org-1',
				officeRunning: true,
				conversation: channel,
				snapshot,
				ctx,
				send: vi.fn(),
				load: vi.fn()
			})
		).rejects.toThrow('Provide at least two choices');
	});

	it('preserves operationId across outcome_unknown retries for the same /task form and rotates after definite failures', async () => {
		const run = createLiveCommandExecutor();
		const form = baseForm('task');
		const create = vi
			.fn()
			.mockRejectedValueOnce({
				source: 'app',
				code: 'outcome_unknown',
				message: 'Timeout waiting for response.'
			})
			.mockResolvedValueOnce({ id: 'task-1', ref: 'T-A100' })
			.mockRejectedValueOnce({
				source: 'api',
				code: 'validation',
				message: 'Bad title'
			})
			.mockResolvedValueOnce({ id: 'task-2', ref: 'T-A101' });

		const call = (activeForm = form) =>
			run({
				form: activeForm,
				values: { title: 'Idempotent task', project: 'proj-atlas' },
				organizationId: 'org-1',
				officeRunning: true,
				conversation: channel,
				snapshot,
				ctx,
				send: vi.fn(),
				load: vi.fn(),
				tasksApi: { create }
			});

		await expect(call()).rejects.toMatchObject({ code: 'outcome_unknown' });
		await expect(call()).resolves.toBe('Created task T-A100: "Idempotent task"');
		expect(create.mock.calls[0][1].operationId).toBe(create.mock.calls[1][1].operationId);

		const nextForm = baseForm('task');
		await expect(call(nextForm)).rejects.toMatchObject({ code: 'validation' });
		await expect(call(nextForm)).resolves.toBe('Created task T-A101: "Idempotent task"');
		expect(create.mock.calls[2][1].operationId).not.toBe(create.mock.calls[1][1].operationId);
		expect(create.mock.calls[3][1].operationId).not.toBe(create.mock.calls[2][1].operationId);
	});
});
