// Slash command forms and "Turn into…" (CHAT-9 / T-A774).
// `/task` and `/ask` execute live through `workItemsApi.create` and `msg.send` (`kind: 'request'`);
// `/files` opens the conversation's files panel directly. Legacy forms keep sample-only previews.
import type { ChatMember } from './engine';
import { remindDelay, turnInto, type Slash } from './model';
import type { ChatMessage, Conversation } from './types';

export interface CommandField {
	id: string;
	label: string;
	kind: 'text' | 'textarea' | 'select' | 'checkbox';
	value: string;
	placeholder?: string;
	options?: { value: string; label: string }[];
	required?: boolean;
}

export interface CommandForm {
	command: 'bug' | 'request' | 'task' | 'ask' | 'status' | 'wake' | 'remind';
	/** True when submitting executes a live backend write (no "Sample data" badge). */
	live?: boolean;
	title: string;
	description: string;
	fields: CommandField[];
	submit: string;
	/** Fallback confirmation text for sample-only forms. */
	done: (values: Record<string, string>) => string;
}

export interface CommandEnv {
	projects: { id: string; name: string; ownerTeamId?: string }[];
	teams?: { id: string; name: string }[];
	members: ChatMember[];
	/** The conversation the command was typed in, for defaults and reminders. */
	conversationTitle: string;
	defaultProjectId?: string;
	conversationId?: string;
	conversationKind?: Conversation['kind'];
}

const NOT_SAVED = 'Sample data: nothing was saved.';
const project = (env: CommandEnv, value = '', optional = false): CommandField => {
	const projectOptions = env.projects.map((p) => ({ value: p.id, label: p.name }));
	const options = optional
		? [{ value: '', label: 'No project' }, ...projectOptions]
		: projectOptions;
	const initial = value || env.defaultProjectId || (optional ? '' : (env.projects[0]?.id ?? ''));
	return {
		id: 'project',
		label: 'Project',
		kind: 'select',
		value: initial,
		options,
		required: !optional
	};
};
const projectName = (env: CommandEnv, id: string) =>
	env.projects.find((p) => p.id === id)?.name ?? 'the project';
const person = (env: CommandEnv, handle: string | undefined) =>
	handle ? env.members.find((m) => m.handle.toLowerCase() === handle) : undefined;

/** The form for a parsed slash command, or the sentence to show when it can't open one. */
export function commandForm(
	cmd: Extract<Slash, { ok: true }>,
	env: CommandEnv
): CommandForm | { error: string } {
	switch (cmd.name) {
		case 'bug':
			return bugForm(env, cmd.rest, '');
		case 'request':
			return requestForm(env, cmd.rest, '');
		case 'task': {
			const who = cmd.handle ? person(env, cmd.handle) : undefined;
			if (cmd.handle && (!who || who.former)) {
				return { error: `There is no agent or person @${cmd.handle}.` };
			}
			return taskForm(env, cmd.rest, '', who);
		}
		case 'ask': {
			const who = person(env, cmd.handle);
			if (!who || who.kind !== 'agent' || who.former) {
				return { error: `There is no agent @${cmd.handle}.` };
			}
			return askForm(env, who, cmd.rest);
		}
		case 'files':
			return { error: 'Open Files from an active conversation.' };
		case 'status':
			return {
				command: 'status',
				title: 'Post the project status',
				description:
					'Posts the live status card here (project-status-ux.md). The card comes with the status feature.',
				fields: [
					project(
						env,
						env.projects.find(
							(p) => cmd.rest && p.name.toLowerCase().includes(cmd.rest.toLowerCase())
						)?.id
					)
				],
				submit: 'Post status card',
				done: (v) =>
					`The status card for ${projectName(env, v.project)} would be posted here. ${NOT_SAVED}`
			};
		case 'wake': {
			const who = person(env, cmd.handle);
			if (!who || who.kind !== 'agent' || who.former)
				return { error: `There is no agent @${cmd.handle}.` };
			return {
				command: 'wake',
				title: `Run ${who.name} now`,
				description: `${who.name} starts a session now instead of waiting for its next run.`,
				fields: [],
				submit: 'Run now',
				done: () => `${who.name} would be woken now. ${NOT_SAVED}`
			};
		}
		case 'remind': {
			const r = remindDelay(cmd.rest);
			return {
				command: 'remind',
				title: 'Remind me',
				description: `About ${env.conversationTitle}.`,
				fields: [
					{
						id: 'when',
						label: 'When',
						kind: 'select',
						value: r ? String(r.ms) : '3600000',
						options: [
							['in 30 minutes', 1_800_000],
							['in 1 hour', 3_600_000],
							['in 2 hours', 7_200_000],
							['tomorrow', 86_400_000]
						]
							.map(([label, ms]) => ({ value: String(ms), label: String(label) }))
							.concat(
								r && ![1_800_000, 3_600_000, 7_200_000, 86_400_000].includes(r.ms)
									? [{ value: String(r.ms), label: `in ${r.ms / 60_000} minutes` }]
									: []
							)
					},
					{ id: 'what', label: 'About', kind: 'text', value: r ? r.what : cmd.rest }
				],
				submit: 'Set reminder',
				done: (v) =>
					`Reminder set for ${env.conversationTitle}${v.what ? `: ${v.what}` : ''}. ${NOT_SAVED}`
			};
		}
	}
}

/** Turn into… on a message's ⋯: the same forms, filled from the message. */
export function turnForm(
	into: 'bug' | 'request' | 'task',
	m: ChatMessage,
	env: CommandEnv
): CommandForm {
	const { title, body } = turnInto(m, into);
	if (into === 'bug') return bugForm(env, title, body);
	if (into === 'request') return requestForm(env, title, body);
	return taskForm(env, title, body, undefined);
}

function bugForm(env: CommandEnv, title: string, body: string): CommandForm {
	return {
		command: 'bug',
		title: 'Report a bug',
		description: 'Prefilled from chat. You can change anything before you send it.',
		fields: [
			{ id: 'title', label: 'Title', kind: 'text', value: title, required: true },
			{ id: 'happened', label: 'What happened', kind: 'textarea', value: body, required: true },
			project(env)
		],
		submit: 'Report bug',
		done: (v) => `Bug "${v.title}" drafted for ${projectName(env, v.project)}. ${NOT_SAVED}`
	};
}

function requestForm(env: CommandEnv, title: string, body: string): CommandForm {
	return {
		command: 'request',
		title: 'Send a feature request',
		description: 'A request is its own thing (REQ-n), not a chat message.',
		fields: [
			{ id: 'title', label: 'What do you need', kind: 'text', value: title, required: true },
			{ id: 'why', label: 'Why', kind: 'textarea', value: body },
			project(env)
		],
		submit: 'Send request',
		done: (v) => `Request "${v.title}" drafted for ${projectName(env, v.project)}. ${NOT_SAVED}`
	};
}

function taskForm(
	env: CommandEnv,
	title: string,
	body: string,
	who: ChatMember | undefined
): CommandForm {
	const teams = env.teams ?? [];
	const fields: CommandField[] = [
		{ id: 'title', label: 'Title', kind: 'text', value: title, required: true },
		{ id: 'description', label: 'Description', kind: 'textarea', value: body },
		{
			id: 'assignee',
			label: 'Assignee',
			kind: 'select',
			value: who?.id ?? '',
			options: [
				{ value: '', label: 'Unassigned' },
				...env.members
					.filter((m) => !m.former && !m.owner)
					.map((m) => ({ value: m.id, label: m.name }))
			]
		},
		project(env, env.defaultProjectId ?? env.projects[0]?.id ?? '', env.projects.length === 0)
	];
	if (teams.length > 0) {
		fields.push({
			id: 'team',
			label: 'Accountable team',
			kind: 'select',
			value: teams[0].id,
			options: teams.map((t) => ({ value: t.id, label: t.name }))
		});
	}
	return {
		command: 'task',
		live: true,
		title: who ? `Assign a task to ${who.name}` : 'New task',
		description: `Creates a real task in To do from ${env.conversationTitle}.`,
		fields,
		submit: 'Create task',
		done: (v) => `Created task "${v.title}".`
	};
}

function askForm(env: CommandEnv, who: ChatMember, question: string): CommandForm {
	const agents = env.members.filter((m) => !m.former && m.kind === 'agent');
	return {
		command: 'ask',
		live: true,
		title: `Ask ${who.name}`,
		description: `Posts a structured ask in ${env.conversationTitle} addressed to ${who.name}.`,
		fields: [
			{
				id: 'agent',
				label: 'Agent',
				kind: 'select',
				value: who.id,
				options: agents.map((m) => ({ value: m.id, label: `${m.name} (@${m.handle})` })),
				required: true
			},
			{
				id: 'question',
				label: 'Question',
				kind: 'textarea',
				value: question,
				placeholder: 'What decision or answer do you need?',
				required: true
			},
			{
				id: 'options',
				label: 'Choices (one per line)',
				kind: 'textarea',
				value: '',
				placeholder: 'Leave blank for a free-text answer, or list 2–6 options'
			},
			{
				id: 'blocks',
				label: 'Blocks task',
				kind: 'text',
				value: '',
				placeholder: 'Optional task ref, e.g. T-A42'
			},
			{
				id: 'required',
				label: 'Required (blocks agent until answered)',
				kind: 'checkbox',
				value: 'false'
			}
		],
		submit: 'Send ask',
		done: () => `Ask sent to ${who.name}.`
	};
}
