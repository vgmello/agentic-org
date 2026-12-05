/** "8 Nov": a short date for lists and pages (no year, no time). */
export const shortDate = (iso: string): string =>
	new Date(iso).toLocaleDateString('en-GB', { day: 'numeric', month: 'short' });
