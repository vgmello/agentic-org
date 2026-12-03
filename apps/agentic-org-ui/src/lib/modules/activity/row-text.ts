import type { ActivityRow } from './types';

const LINK_TOKEN = /\{link\}/g;

/**
 * An activity row's sentence with the server's `{link}` template token filled in.
 * The token stands for the row's subject: show its title, or drop the token when the row has none.
 */
export function activityRowText(row: Pick<ActivityRow, 'text' | 'href'>): string {
	if (!LINK_TOKEN.test(row.text)) return row.text;
	LINK_TOKEN.lastIndex = 0;
	const label = row.href?.label.trim();
	return row.text
		.replace(LINK_TOKEN, label ?? '')
		.replace(/\s{2,}/g, ' ')
		.trim();
}
