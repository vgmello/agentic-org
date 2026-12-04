import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { AttachmentMeta } from '$lib/platform/http/attachments';
import AttachmentGallery from './AttachmentGallery.svelte';
import DocumentAttachmentChip from './DocumentAttachmentChip.svelte';

const csvFile: AttachmentMeta = {
	id: 'att-csv-1',
	filename: 'backlog-office-audit.csv',
	title: 'backlog-office-audit.csv',
	artifact_status: 'final',
	mime_type: 'text/csv',
	byte_count: 113_664,
	uploaded_by_employee_id: 'emp-1',
	created_at: '2026-12-04T13:33:00.000Z'
};

const pdfDraft: AttachmentMeta = {
	id: 'att-pdf-2',
	filename: 'architecture-spec.pdf',
	title: 'architecture-spec.pdf',
	artifact_status: 'draft',
	mime_type: 'application/pdf',
	byte_count: 245_760,
	page_count: 12,
	uploaded_by_employee_id: 'emp-1',
	created_at: '2026-12-04T13:34:00.000Z'
};

describe('DocumentAttachmentChip and AttachmentGallery file cards', () => {
	it('renders a tall full-card clickable button with type badge, size, and semantic tone in default mode', () => {
		const { body } = render(DocumentAttachmentChip, {
			props: { attachment: csvFile, organizationId: 'org-1' }
		});
		expect(body).toContain('data-testid="document-attachment-chip"');
		expect(body).toContain('data-attachment-id="att-csv-1"');
		expect(body).toContain('data-testid="download-attachment"');
		expect(body).toContain('<span class="sr-only">Download</span>');
		expect(body).not.toContain('aria-label="Download ');
		expect(body).toContain('min-h-32');
		expect(body).toContain('bg-positive/15 text-positive-text');
		expect(body).toContain('backlog-office-audit.csv');
		expect(body).toContain('CSV');
		expect(body).toContain('111 KB');
		expect(body).not.toContain('data-testid="artifact-status"');
	});

	it('renders page count, draft status badge, and disabled state when organizationId is absent', () => {
		const { body } = render(DocumentAttachmentChip, {
			props: { attachment: pdfDraft }
		});
		expect(body).toContain('architecture-spec.pdf');
		expect(body).toContain('PDF');
		expect(body).toContain('240 KB · 12 pp.');
		expect(body).toContain('data-testid="artifact-status"');
		expect(body).toContain('Draft');
		expect(body).toContain('bg-danger/15 text-danger-text');
		expect(body).toContain('disabled');
	});

	it('renders a compact clickable horizontal file card when compact is true', () => {
		const { body } = render(DocumentAttachmentChip, {
			props: { attachment: csvFile, organizationId: 'org-1', compact: true }
		});
		expect(body).toContain('min-h-14');
		expect(body).toContain('data-testid="download-attachment"');
		expect(body).toContain('backlog-office-audit.csv');
		expect(body).toContain('CSV');
		expect(body).toContain('111 KB');
	});

	it('renders multiple non-image file cards cleanly inside AttachmentGallery', () => {
		const { body } = render(AttachmentGallery, {
			props: { attachments: [csvFile, pdfDraft], organizationId: 'org-1' }
		});
		expect(body).toContain('aria-label="Attachments"');
		expect(body).toContain('data-attachment-id="att-csv-1"');
		expect(body).toContain('data-attachment-id="att-pdf-2"');
	});
});
