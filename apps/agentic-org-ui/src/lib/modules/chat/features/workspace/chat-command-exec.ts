// Live execution for chat slash commands (`/task` -> real work item creation, `/ask` -> structured ask).
// Fails closed when the office is offline, unauthorized, or missing required context.
import {
	CHAT_LIMITS,
	type AskOption,
	type ChatContext,
	type CommandForm,
	type Conversation
} from '$lib/modules/messaging';
import { newId } from '$lib/modules/organization/commands';
import { workItemsApi, type WorkItemsApi } from '$lib/modules/workitems';
import { toAppError, type OrgSnapshot } from '$lib/proto';
import type { sender } from '../../api';

export interface LiveChatCommandContext {
	form: CommandForm;
	values: Record<string, string>;
	organizationId: string;
	officeRunning: boolean;
	conversation: Conversation | undefined;
	snapshot: OrgSnapshot;
	ctx: ChatContext;
	send: ReturnType<typeof sender>;
	load: () => Promise<void>;
	operationId?: string;
	tasksApi?: Pick<WorkItemsApi, 'create'>;
}

function parseAskOptions(raw: string | undefined): AskOption[] | undefined {
	if (!raw) return undefined;
	const lines = raw
		.split('\n')
		.map((line) => line.trim())
		.filter((line) => line.length > 0)
		.slice(0, CHAT_LIMITS.askOptionsMax);
	if (lines.length === 0) return undefined;
	if (lines.length === 1) {
		throw new Error('Provide at least two choices (one per line), or leave Choices blank.');
	}
	return lines.map((label, i) => ({ id: `opt-${i + 1}`, label }));
}

export async function executeLiveChatCommand(input: LiveChatCommandContext): Promise<string> {
	const { form, values, organizationId, officeRunning, conversation, snapshot, ctx, send, load } =
		input;
	if (!officeRunning) {
		throw new Error("The office isn't running. Restart it from Offices.");
	}
	if (!organizationId) {
		throw new Error('Select an organization before running commands.');
	}

	if (form.command === 'task') {
		const title = (values.title ?? '').trim();
		if (!title) throw new Error('Title is needed.');
		const description = (values.description ?? '').trim();
		const projectId = (values.project ?? '').trim() || null;
		const projectTeamId = projectId
			? snapshot.project_teams?.find((pt) => pt.project_id === projectId)?.team_id
			: undefined;
		const teamId = projectTeamId || (values.team ?? '').trim() || snapshot.teams[0]?.id || '';
		if (!teamId && !projectId) {
			throw new Error('Choose a project or accountable team before creating a task.');
		}
		const assigneeId = (values.assignee ?? '').trim() || null;
		const api = input.tasksApi ?? workItemsApi;
		const created = await api.create(organizationId, {
			operationId: input.operationId ?? newId(),
			type: 'task',
			title,
			description,
			projectId,
			teamId,
			assignedTeamId: null,
			assigneeId,
			priority: 'normal',
			severity: null
		});
		return `Created task ${created.ref}: "${title}"`;
	}

	if (form.command === 'ask') {
		if (!conversation) throw new Error('Open a conversation before sending an ask.');
		if (conversation.archived) throw new Error('Cannot post an ask in an archived conversation.');
		const agentId = (values.agent ?? '').trim();
		const agent = ctx.members.find((m) => m.id === agentId && m.kind === 'agent' && !m.former);
		if (!agent) throw new Error('Choose an active agent to ask.');
		const question = (values.question ?? '').trim();
		if (!question) throw new Error('Question is needed.');
		const options = parseAskOptions(values.options);
		const blocks = (values.blocks ?? '').trim() || undefined;
		const required = values.required === 'true' ? true : undefined;
		await send({
			method: 'msg.send',
			conversation_id: conversation.id,
			kind: 'request',
			addressed_to: agent.id,
			body: question,
			...(options ? { options } : {}),
			...(blocks ? { blocks } : {}),
			...(required ? { required } : {})
		});
		await load();
		return `Ask sent to ${agent.name}.`;
	}

	throw new Error(`Unsupported live command: /${form.command}`);
}

function isOutcomeUnknown(err: unknown): boolean {
	if (typeof err === 'object' && err !== null && 'code' in err) {
		if ((err as { code?: unknown }).code === 'outcome_unknown') return true;
	}
	return toAppError(err).code === 'outcome_unknown';
}

/**
 * Stateful command runner that preserves the `/task` `operationId` across `outcome_unknown` retries
 * for the same opened form so clicking Submit again is idempotent.
 */
export function createLiveCommandExecutor() {
	let pendingTaskOp: { form: CommandForm; operationId: string } | undefined;

	return async function run(input: LiveChatCommandContext): Promise<string> {
		const operationId =
			input.form.command === 'task'
				? (input.operationId ??
					(pendingTaskOp?.form === input.form ? pendingTaskOp.operationId : newId()))
				: input.operationId;
		if (input.form.command === 'task' && operationId) {
			pendingTaskOp = { form: input.form, operationId };
		}
		try {
			const result = await executeLiveChatCommand({ ...input, operationId });
			if (input.form.command === 'task') pendingTaskOp = undefined;
			return result;
		} catch (err) {
			if (input.form.command === 'task' && !isOutcomeUnknown(err)) {
				pendingTaskOp = undefined;
			}
			throw err;
		}
	};
}
