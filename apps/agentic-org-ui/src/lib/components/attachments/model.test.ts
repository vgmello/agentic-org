import { describe, expect, it } from 'vitest';
import { attachmentLimitMessage, fileCardAppearance } from './model';

describe('attachmentLimitMessage', () => {
	it('uses the singular for a one-file field', () => {
		expect(attachmentLimitMessage(1)).toBe('You can attach up to 1 file.');
	});

	it('uses the plural for larger limits', () => {
		expect(attachmentLimitMessage(10)).toBe('You can attach up to 10 files.');
	});
});

describe('fileCardAppearance', () => {
	it.each([
		['text/csv', 'backlog-office-audit.csv', { icon: 'spreadsheet', tone: 'positive' }],
		[
			'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
			'budget.xlsx',
			{ icon: 'spreadsheet', tone: 'positive' }
		],
		['application/pdf', 'architecture-spec.pdf', { icon: 'document', tone: 'danger' }],
		['text/markdown', 'notes.md', { icon: 'document', tone: 'neutral' }],
		['application/json', 'payload.json', { icon: 'code', tone: 'brand' }],
		['application/zip', 'bundle.zip', { icon: 'archive', tone: 'warning' }],
		['application/octet-stream', 'artifact.bin', { icon: 'file', tone: 'brand' }]
	] as const)('maps %s (%s) to semantic icon and tone', (mime, filename, expected) => {
		expect(fileCardAppearance(mime, filename)).toEqual(expected);
	});
});
