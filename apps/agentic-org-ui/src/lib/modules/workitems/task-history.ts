import type { Member, Team } from '$lib/proto';
import { asNum, asRec, asStr, asStrList, type Rec } from '$lib/platform/http/decode';
import { STATUS_WORD } from './present';
import type { TaskStatus, TaskType } from './types';

/** One readable line for an office task history `change`, keyed on its `type` (doc-49 §7.1). */
export interface HistoryLine {
	kind: string;
	text: string;
	note?: string;
}

interface Names {
	teamsById: ReadonlyMap<string, Team>;
	membersById: ReadonlyMap<string, Member>;
}

const FIELD_WORD: Record<string, string> = { body_markdown: 'description' };

const status = (raw: unknown) => STATUS_WORD[raw as TaskStatus] ?? String(raw).replace(/_/g, ' ');

function moved(c: Rec): string {
	const from = asStr(c.from);
	const to = asStr(c.to);
	if (from && to) return `moved it from ${status(from)} to ${status(to)}`;
	if (to) return `moved it to ${status(to)}`;
	return 'changed its status';
}

function list(words: string[]): string {
	return words.length < 2
		? (words[0] ?? '')
		: `${words.slice(0, -1).join(', ')} and ${words.at(-1)}`;
}

function steps(c: Rec, one: string, many: string): string {
	const count = asNum(c.count);
	return count ? many.replace('{n}', String(count)) : one;
}

function updated(c: Rec): string {
	if (asStrList(c.added_attachment_ids).length) return 'attached a file';
	if (asStrList(c.removed_attachment_ids).length) return 'removed a file';
	const fields = asStrList(c.fields).map((f) => FIELD_WORD[f] ?? f.replace(/_/g, ' '));
	return fields.length ? `changed the ${list(fields)}` : 'updated this task';
}

function assigned(c: Rec, names: Names): string {
	const to = asRec(c.to);
	const team = asStr(to?.assigned_team_id);
	const member = asStr(to?.assignee_id);
	if (!team && !member) return 'unassigned it';
	const who = [
		team && (names.teamsById.get(team)?.name ?? 'a former team'),
		member && (names.membersById.get(member)?.name ?? 'a former member')
	].filter(Boolean);
	return `assigned it to ${who.join(' · ')}`;
}

function checked(c: Rec): string {
	const verb = c.done === false ? 'unchecked' : 'checked';
	const text = asStr(c.text);
	return asNum(c.count) || !text
		? steps(c, `${verb} a checklist step`, `${verb} {n} checklist steps`)
		: `${verb} '${text}'`;
}

export function describeChange(raw: unknown, taskType: TaskType, names: Names): HistoryLine {
	const c = asRec(raw) ?? {};
	const type = asStr(c.type) ?? 'unknown';
	const note =
		asStr(c.note) || (c.to === 'blocked' ? asStr(c.blocked_reason) : undefined) || undefined;
	const line = (kind: string, text: string): HistoryLine => ({
		kind,
		text,
		...(note ? { note } : {})
	});
	switch (type) {
		case 'created':
			return line('created', `created this ${taskType}`);
		case 'task_updated':
			return line('edited', updated(c));
		case 'status_changed':
			return line('status', moved(c));
		case 'assignment_changed':
			return line('assigned', assigned(c, names));
		case 'comment_added':
			return line('comment', 'posted a shared comment');
		case 'watcher_added':
			return line('watched', 'started watching');
		case 'watcher_removed':
			return line('watched', 'stopped watching');
		case 'dependency_added':
			return line('linked', `linked ${asStr(c.depends_on_key) ?? 'a task'} as a prerequisite`);
		case 'dependency_removed':
			return line('linked', `removed the prerequisite ${asStr(c.depends_on_key) ?? 'task'}`);
		case 'checklist_step_added':
			return line('step', steps(c, 'added a checklist step', 'added {n} checklist steps'));
		case 'checklist_step_checked':
			return line('step', checked(c));
		case 'checklist_step_edited':
			return line('step', 'edited a checklist step');
		case 'checklist_step_removed':
			return line('step', 'removed a checklist step');
		case 'checklist_step_moved':
			return line('step', 'reordered a checklist step');
		case 'final_summary_set':
			return line('summary', 'recorded the outcome');
		case 'task_repository_branch_recorded':
			return line('branch', `recorded branch ${asStr(c.branch) ?? ''}`.trim());
		default:
			// Kept as 'unknown' so it renders as "Unknown change" (§7.1); the text still names the type.
			return line('unknown', `made a ${type.replace(/_/g, ' ')} change`);
	}
}
