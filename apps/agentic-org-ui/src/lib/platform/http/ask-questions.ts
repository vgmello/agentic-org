import { asBool, asRec, asStr } from './decode';

export interface AskOption {
	id: string;
	label: string;
	/** One line under the label. */
	description?: string;
	is_default?: boolean;
}

export type QuestionType = 'choice' | 'yes_no' | 'free_text';

export interface AskQuestion {
	id: string;
	question_type: QuestionType;
	prompt: string;
	options?: AskOption[];
	allow_multiple?: boolean;
	default_option?: string;
	default_value?: string;
	optional?: boolean;
}

export interface QuestionAnswer {
	question_id: string;
	option_ids?: string[];
	text?: string;
}

const YES_NO: AskOption[] = [
	{ id: 'yes', label: 'Yes' },
	{ id: 'no', label: 'No' }
];

/** The options a question offers: its own, or Yes and No. */
export const optionsOf = (q: AskQuestion): AskOption[] =>
	q.question_type === 'yes_no' ? YES_NO : q.question_type === 'choice' ? (q.options ?? []) : [];

export function normalizeOptions(raw: unknown): AskOption[] | undefined {
	if (!Array.isArray(raw)) return undefined;
	const options: AskOption[] = [];
	for (const entry of raw) {
		const r = asRec(entry);
		const id = asStr(r?.id);
		const label = asStr(r?.label);
		if (!id || !label || options.some((o) => o.id === id)) continue;
		const description = asStr(r?.description);
		const isDefault = asBool(r?.is_default);
		options.push({
			id,
			label,
			...(description ? { description } : {}),
			...(isDefault !== undefined ? { is_default: isDefault } : {})
		});
	}
	return options.length ? options : undefined;
}

function normalizeQuestion(raw: unknown): AskQuestion | undefined {
	const r = asRec(raw);
	const id = asStr(r?.id);
	const prompt = asStr(r?.prompt);
	const type = asStr(r?.question_type);
	if (!id || !prompt || (type !== 'choice' && type !== 'yes_no' && type !== 'free_text'))
		return undefined;
	const options = normalizeOptions(r?.options);
	const def = asStr(r?.default_option) || asStr(r?.default_value) || undefined;
	const question: AskQuestion = { id, question_type: type, prompt };
	if (options) question.options = options;
	if (asBool(r?.allow_multiple)) question.allow_multiple = true;
	if (def) question.default_option = question.default_value = def;
	if (asBool(r?.optional)) question.optional = true;
	return question;
}

export function normalizeQuestions(raw: unknown, strict = true): AskQuestion[] | undefined {
	if (!Array.isArray(raw)) return undefined;
	const valid: AskQuestion[] = [];
	for (const entry of raw) {
		const q = normalizeQuestion(entry);
		if (
			!q ||
			(strict &&
				((q.question_type === 'choice' && !q.options?.length) || valid.some((v) => v.id === q.id)))
		) {
			if (strict) return undefined;
			continue;
		}
		valid.push(q);
	}
	return valid.length ? valid : undefined;
}
