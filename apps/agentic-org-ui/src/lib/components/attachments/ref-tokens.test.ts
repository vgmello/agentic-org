import { describe, expect, it } from 'vitest';
import type { AttachmentMeta } from '$lib/platform/http/attachments';
import {
	attachmentRefLabels,
	buildAttachmentRefLookup,
	deleteAttachmentRefTokenBeforeCaret,
	hasMatchingAttachmentRef,
	insertAttachmentRefTokens,
	labelledAttachmentIds,
	relabelAttachmentMap,
	renumberAttachmentRefTokens
} from './ref-tokens';

const meta = (id: string, filename: string, mime_type: string): AttachmentMeta => ({
	id,
	filename,
	title: filename,
	artifact_status: 'final',
	mime_type,
	byte_count: 1024,
	uploaded_by_employee_id: 'you',
	created_at: '2026-12-05T00:00:00Z'
});

describe('inline attachment reference tokens', () => {
	it('numbers images and files independently in tray order', () => {
		const labels = attachmentRefLabels([
			{ mimeType: 'image/png' },
			{ mimeType: 'application/pdf' },
			{ mimeType: 'image/jpeg' },
			{ mimeType: 'text/plain' }
		]);
		expect(labels).toEqual(['Image 1', 'File 1', 'Image 2', 'File 2']);
	});

	it('inserts tokens spaced cleanly around existing words and caret', () => {
		expect(insertAttachmentRefTokens('Look at this', 12, 12, ['Image 1'])).toEqual({
			text: 'Look at this [Image 1] ',
			caret: 23
		});
		expect(insertAttachmentRefTokens('Before after', 6, 6, ['File 1'])).toEqual({
			text: 'Before [File 1] after',
			caret: 15
		});
		expect(insertAttachmentRefTokens('', 0, 0, ['Image 1', 'Image 2'])).toEqual({
			text: '[Image 1] [Image 2] ',
			caret: 20
		});
	});

	it('removes a deleted attachment token and renumbers remaining tokens in a single pass', () => {
		const before = labelledAttachmentIds([
			{ localId: 'a', mimeType: 'image/png' },
			{ localId: 'b', mimeType: 'image/png' },
			{ localId: 'c', mimeType: 'application/pdf' }
		]);
		const after = labelledAttachmentIds([
			{ localId: 'b', mimeType: 'image/png' },
			{ localId: 'c', mimeType: 'application/pdf' }
		]);
		const map = relabelAttachmentMap(before, after);
		expect(
			renumberAttachmentRefTokens('See [Image 1] and [Image 2] with [File 1] and [Image 9]', map)
		).toBe('See and [Image 1] with [File 1] and [Image 9]');
	});

	it('deletes an active token atomically on Backspace without touching inactive text', () => {
		const text = 'Check [Image 1]';
		expect(
			deleteAttachmentRefTokenBeforeCaret(text, text.length, text.length, ['Image 1'])
		).toEqual({
			text: 'Check ',
			caret: 6,
			deletedLabel: 'Image 1'
		});
		expect(
			deleteAttachmentRefTokenBeforeCaret('Check [Image 2]', 15, 15, ['Image 1'])
		).toBeUndefined();
		expect(
			deleteAttachmentRefTokenBeforeCaret('Check [Image 1] ', 16, 16, ['Image 1'])
		).toBeUndefined();
	});

	it('builds lookup for sent messages and detects matching references', () => {
		const atts = [
			meta('a1', 'one.png', 'image/png'),
			meta('a2', 'spec.pdf', 'application/pdf'),
			meta('a3', 'two.webp', 'image/webp')
		];
		const lookup = buildAttachmentRefLookup(atts);
		expect(lookup.get('Image 1')).toMatchObject({ kind: 'image', imageIndex: 0 });
		expect(lookup.get('Image 2')).toMatchObject({ kind: 'image', imageIndex: 1 });
		expect(lookup.get('File 1')).toMatchObject({ kind: 'file', imageIndex: -1 });
		expect(hasMatchingAttachmentRef('See [Image 2] and [File 1]', atts)).toBe(true);
		expect(hasMatchingAttachmentRef('See [Image 9]', atts)).toBe(false);
	});
});
