// Composer state, mentions, slash commands and turn-into helpers (CHAT-7, CHAT-9, CHAT-14).
import { memberOf, mentionsIn, type ChatContext, type ChatMember } from './engine';
import { plain } from './markdown';
import { nonMemberView } from './model-asks';
import { nameOf } from './model-sidebar';
import type { ChatMessage, ChatState, Conversation } from './types';

export const foldText = (t: string) =>
	t
		.normalize('NFKD')
		.replace(/[\u0300-\u036f]/g, '')
		.toLowerCase();

/** Whether a keydown in the composer sends: Enter by default, never mid-composition, Shift+Enter is a new line. */
export function sendsOnKey(
	e: Pick<KeyboardEvent, 'key' | 'shiftKey' | 'metaKey' | 'ctrlKey' | 'isComposing' | 'keyCode'>,
	enterSends: boolean
): boolean {
	if (e.key !== 'Enter' || e.isComposing || e.keyCode === 229) return false;
	return e.metaKey || e.ctrlKey || (enterSends && !e.shiftKey);
}

export interface ComposerState {
	/** Whether the viewer can write here. */
	canWrite: boolean;
	/** The line under or instead of the box. */
	note?: string;
	/** Agents this message would wake. */
	wakes: string[];
}

export function cannotRunWords(ctx: ChatContext, id: string): string {
	const name = nameOf(ctx, id);
	return memberOf(ctx, id)?.handle === 'hr'
		? `${name} can't run right now, so it won't answer yet. To hire, use Hire and fill in the details yourself.`
		: `${name} can't run right now, so it won't answer yet.`;
}

export function cannotRunFor(
	ctx: ChatContext,
	c: Conversation,
	body: string,
	cannotRun: readonly string[] = []
): string[] {
	const reached =
		c.kind === 'dm' ? c.members.filter((id) => id !== ctx.actor) : mentionsIn(body, ctx);
	return reached.filter((id) => cannotRun.includes(id));
}

export function composerState(
	s: ChatState,
	ctx: ChatContext,
	c: Conversation,
	officeRunning: boolean,
	cannotRun: readonly string[] = []
): ComposerState {
	if (!officeRunning)
		return {
			canWrite: false,
			note: "The office isn't running. Restart it from Offices.",
			wakes: []
		};
	if (c.archived)
		return {
			canWrite: false,
			note: `${c.kind === 'channel' ? `#${c.name}` : 'This conversation'} is archived.`,
			wakes: []
		};
	const gone =
		c.kind === 'dm' ? c.members.map((id) => memberOf(ctx, id)).find((m) => m?.former) : undefined;
	if (gone) return { canWrite: false, note: `${gone.name} was offboarded.`, wakes: [] };
	const outside = nonMemberView(ctx, c);
	if (outside) {
		const agent = c.members.map((id) => memberOf(ctx, id)).find((m) => m?.kind === 'agent');
		const note = outside.owner
			? `Reading as the owner. To weigh in, message ${agent?.name ?? 'a member'}.`
			: outside.action === 'join'
				? 'Join this channel to write here.'
				: outside.action === 'request'
					? 'Request an invitation to write here.'
					: outside.action === 'requested'
						? 'Invitation requested. You can write once a member adds you.'
						: "You're not in this conversation.";
		return { canWrite: false, note, wakes: [] };
	}
	const others = c.kind === 'dm' ? c.members.filter((id) => id !== ctx.actor) : [];
	const blocked = cannotRunFor(ctx, c, '', cannotRun);
	if (blocked.length) return { canWrite: true, note: cannotRunWords(ctx, blocked[0]), wakes: [] };
	const paused = others.filter((id) => s.presence[id] === 'paused');
	if (paused.length)
		return {
			canWrite: true,
			note: `${paused.map((id) => nameOf(ctx, id)).join(' and ')} ${paused.length === 1 ? 'is' : 'are'} paused and will not read this until resumed.`,
			wakes: []
		};
	return { canWrite: true, wakes: [] };
}

export function wakesFor(s: ChatState, ctx: ChatContext, c: Conversation, body: string): string[] {
	if (c.kind === 'dm')
		return c.members.filter((id) => id !== ctx.actor && s.presence[id] === 'available');
	return mentionsIn(body, ctx).filter(
		(id) => memberOf(ctx, id)?.kind === 'agent' && s.presence[id] === 'available'
	);
}

export interface MentionQuery {
	start: number;
	query: string;
	/** True when completing after `/ask @` or `/wake @`: only agents are offered, and never `@here`. */
	agentsOnly?: boolean;
}

export function mentionAt(
	text: string,
	caret: number,
	allowCommands = true
): MentionQuery | undefined {
	const before = text.slice(0, caret);
	const m = /(^|[^\w@])@([\w-]*)$/.exec(before);
	if (!m) return undefined;
	const agentsOnly = allowCommands && /^\/(?:ask|wake)\s+@[\w-]*$/i.test(before);
	return {
		start: caret - m[2].length - 1,
		query: m[2],
		...(agentsOnly ? { agentsOnly: true } : {})
	};
}

export interface MentionOption {
	handle: string;
	name: string;
	kind: 'agent' | 'person' | 'here';
	inConversation?: boolean;
}

/** Who the viewer can message or mention: every current member but the viewer (the owner included). */
export const othersThan = (members: readonly ChatMember[], viewer: string | undefined) =>
	members.filter((m) => !m.former && m.id !== viewer);

/**
 * Conversation members first, then other active org members; `@here` first in channels.
 * When `agentsOnly` is set (e.g. `/ask @`), only active agents are offered and `@here` is omitted.
 */
export function mentionOptions(
	ctx: ChatContext,
	c: Conversation,
	query: string,
	options?: { agentsOnly?: boolean }
): MentionOption[] {
	const q = foldText(query);
	const agentsOnly = options?.agentsOnly === true;
	const hereIds = new Set(c.members.filter((id) => id !== ctx.actor));
	const allActive = ctx.members.filter(
		(m) => !m.former && m.id !== ctx.actor && (!agentsOnly || m.kind === 'agent')
	);
	const matches = (m: ChatMember) =>
		q === '' ||
		foldText(m.name)
			.split(/\s+/)
			.some((w) => w.startsWith(q)) ||
		foldText(m.handle).startsWith(q) ||
		foldText(m.name).startsWith(q);
	const inConv = allActive
		.filter((m) => hereIds.has(m.id) && matches(m))
		.sort((a, b) => a.name.localeCompare(b.name))
		.map((m): MentionOption => ({
			handle: m.handle,
			name: m.name,
			kind: m.kind,
			inConversation: true
		}));
	const outside = allActive
		.filter((m) => !hereIds.has(m.id) && matches(m))
		.sort((a, b) => a.name.localeCompare(b.name))
		.map((m): MentionOption => ({
			handle: m.handle,
			name: m.name,
			kind: m.kind,
			inConversation: false
		}));
	const out: MentionOption[] = [...inConv, ...outside];
	if (c.kind === 'channel' && !agentsOnly && 'here'.startsWith(q)) {
		out.unshift({ handle: 'here', name: "Everyone in this channel's members", kind: 'here' });
	}
	return out.slice(0, 8);
}

export function applyMention(
	text: string,
	at: MentionQuery,
	caret: number,
	handle: string
): { text: string; caret: number } {
	const tail = /^[\w-]*/.exec(text.slice(caret))?.[0].length ?? 0;
	const end = caret + tail;
	const pad = /^\s/.test(text.slice(end)) ? '' : ' ';
	const inserted = `@${handle}${pad}`;
	return {
		text: text.slice(0, at.start) + inserted + text.slice(end),
		caret: at.start + inserted.length
	};
}

export interface ChannelQuery {
	start: number;
	query: string;
}

export interface ChannelOption {
	id: string;
	name: string;
	purpose?: string;
}

/** `#query` just before the caret (at start of text or after whitespace). */
export function channelAt(text: string, caret: number): ChannelQuery | undefined {
	const m = /(^|\s)#([\w.-]*)$/.exec(text.slice(0, caret));
	return m ? { start: caret - m[2].length - 1, query: m[2] } : undefined;
}

/** Non-archived channels matching `query`: current project's first, then prefix matches, then A–Z. */
export function channelOptions(
	conversations: readonly Conversation[],
	current: Conversation,
	query: string
): ChannelOption[] {
	const q = foldText(query);
	const currentProjectId = current.auto?.type === 'project' ? current.auto.project_id : undefined;
	return conversations
		.filter(
			(c): c is Conversation & { name: string } =>
				c.kind === 'channel' && !c.archived && typeof c.name === 'string' && c.name.length > 0
		)
		.filter((c) => q === '' || foldText(c.name).includes(q))
		.sort((a, b) => {
			const aProj =
				currentProjectId !== undefined &&
				a.auto?.type === 'project' &&
				a.auto.project_id === currentProjectId
					? 1
					: 0;
			const bProj =
				currentProjectId !== undefined &&
				b.auto?.type === 'project' &&
				b.auto.project_id === currentProjectId
					? 1
					: 0;
			if (bProj !== aProj) return bProj - aProj;
			const aPrefix = foldText(a.name).startsWith(q) ? 0 : 1;
			const bPrefix = foldText(b.name).startsWith(q) ? 0 : 1;
			if (aPrefix !== bPrefix) return aPrefix - bPrefix;
			return a.name.localeCompare(b.name);
		})
		.slice(0, 8)
		.map((c) => ({ id: c.id, name: c.name, ...(c.purpose ? { purpose: c.purpose } : {}) }));
}

export function applyChannel(
	text: string,
	at: ChannelQuery,
	caret: number,
	name: string
): { text: string; caret: number } {
	const tail = /^[\w.-]*/.exec(text.slice(caret))?.[0].length ?? 0;
	const end = caret + tail;
	const pad = /^\s/.test(text.slice(end)) ? '' : ' ';
	const inserted = `#${name}${pad}`;
	return {
		text: text.slice(0, at.start) + inserted + text.slice(end),
		caret: at.start + inserted.length
	};
}

export type SlashName = 'task' | 'ask' | 'files' | 'bug' | 'request' | 'status' | 'wake' | 'remind';

export interface SlashCommandDef {
	name: SlashName;
	usage: string;
	help: string;
	/** Exact text inserted when picked from the listbox (defaults to `/<name> `). */
	insert?: string;
	/** Runs immediately without a trailing space when the composer has no other text. */
	immediate?: true;
}

export const SLASH_COMMANDS: SlashCommandDef[] = [
	{
		name: 'task',
		usage: '/task [@agent] [title]',
		help: 'Create a task from this conversation'
	},
	{
		name: 'ask',
		usage: '/ask @agent [question]',
		help: 'Ask an agent a structured question',
		insert: '/ask @'
	},
	{
		name: 'files',
		usage: '/files',
		help: "Show this conversation's files",
		immediate: true
	},
	{ name: 'bug', usage: '/bug [what happened]', help: 'Report a bug, prefilled from your text' },
	{ name: 'request', usage: '/request [what you need]', help: 'Send a feature request' },
	{ name: 'status', usage: '/status [project]', help: 'Post the live status card' },
	{ name: 'wake', usage: '/wake @agent', help: 'Run an agent now', insert: '/wake @' },
	{ name: 'remind', usage: '/remind [in 30m] [what]', help: 'Remind you about this conversation' }
];

export type Slash =
	| { ok: true; name: SlashName; args: string; handle?: string; rest: string }
	| { ok: false; message: string; unknown?: true };

function editDistance(a: string, b: string): number {
	const row = Array.from({ length: b.length + 1 }, (_, j) => j);
	for (let i = 1; i <= a.length; i++) {
		let prev = row[0];
		row[0] = i;
		for (let j = 1; j <= b.length; j++) {
			const keep = row[j];
			row[j] = Math.min(row[j] + 1, row[j - 1] + 1, prev + (a[i - 1] === b[j - 1] ? 0 : 1));
			prev = keep;
		}
	}
	return row[b.length];
}

export function parseSlash(text: string): Slash | undefined {
	const m = /^\/([a-z0-9-]+)(?:\s+([\s\S]*))?$/i.exec(text);
	if (!m) return undefined;
	const name = m[1].toLowerCase();
	const cmd = SLASH_COMMANDS.find((c) => c.name === name);
	if (!cmd) {
		const sorted = (t: string) => [...t].sort().join('');
		const near = SLASH_COMMANDS.find(
			(c) => editDistance(c.name, name) <= 1 || sorted(c.name) === sorted(name)
		);
		return {
			ok: false,
			unknown: true,
			message: `No command /${m[1]}.${near ? ` Did you mean /${near.name}?` : ''}`
		};
	}
	const args = (m[2] ?? '').trim();
	const who = /^@([\w-]+)\s*([\s\S]*)$/.exec(args);
	if (cmd.name === 'wake' && !who) return { ok: false, message: `Say which agent: ${cmd.usage}` };
	if (cmd.name === 'ask' && !who)
		return { ok: false, message: `Say which agent to ask: ${cmd.usage}` };
	if (cmd.name === 'files') return { ok: true, name: 'files', args, rest: args };
	if (cmd.name === 'task') {
		return {
			ok: true,
			name: 'task',
			args,
			...(who ? { handle: who[1].toLowerCase(), rest: who[2].trim() } : { rest: args })
		};
	}
	return {
		ok: true,
		name: cmd.name,
		args,
		...(who ? { handle: who[1].toLowerCase(), rest: who[2].trim() } : { rest: args })
	};
}

export const slashSuggestions = (text: string) => {
	const m = /^\/([a-z]*)$/i.exec(text);
	return m ? SLASH_COMMANDS.filter((c) => c.name.startsWith(m[1].toLowerCase())) : [];
};

export function remindDelay(text: string): { ms: number; what: string } | undefined {
	const m = /^in\s+(\d+)\s*(m|h|d)\b\s*([\s\S]*)$/i.exec(text.trim());
	if (!m) return undefined;
	const n = Number(m[1]);
	return {
		ms: n * { m: 60_000, h: 3_600_000, d: 86_400_000 }[m[2].toLowerCase() as 'm'],
		what: m[3].trim()
	};
}

export function turnInto(
	m: ChatMessage,
	into: 'bug' | 'request' | 'task'
): { title: string; body: string } {
	const text = plain(m.body);
	const first = text.split(/(?<=[.?!])\s/)[0] ?? text;
	const title = (first.length > 80 ? first.slice(0, 79).trimEnd() + '…' : first)
		.replace(/^(@[\w-]+\s*)+/, '')
		.trim();
	return {
		title:
			title ||
			(into === 'bug' ? 'Bug from chat' : into === 'task' ? 'Task from chat' : 'Request from chat'),
		body: m.body
	};
}
