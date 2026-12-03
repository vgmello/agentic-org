import { asNonEmptyStr, asNum, asRec, asStr } from './decode';

export type ArtifactStatus = 'draft' | 'review' | 'final' | 'superseded' | 'archived';

const ARTIFACT_STATUSES: ReadonlySet<string> = new Set<ArtifactStatus>([
	'draft',
	'review',
	'final',
	'superseded',
	'archived'
]);

export interface AttachmentMeta {
	id: string;
	filename: string;
	title: string;
	description?: string;
	artifact_status: ArtifactStatus;
	mime_type: string;
	byte_count: number;
	width?: number;
	height?: number;
	page_count?: number;
	uploaded_by_employee_id: string;
	created_at: string;
}

function asArtifactStatus(raw: unknown): ArtifactStatus {
	const str = asStr(raw);
	return str && ARTIFACT_STATUSES.has(str) ? (str as ArtifactStatus) : 'final';
}

export function decodeAttachmentMeta(raw: unknown): AttachmentMeta | undefined {
	const r = asRec(raw);
	const id = asNonEmptyStr(r?.id);
	const filename = asNonEmptyStr(r?.filename);
	const mime_type = asNonEmptyStr(r?.mime_type);
	const byte_count = asNum(r?.byte_count);
	if (!r || !id || !filename || !mime_type || byte_count === undefined) return undefined;
	const description = asStr(r.description);
	const width = asNum(r.width);
	const height = asNum(r.height);
	const page_count = asNum(r.page_count);
	return {
		id,
		filename,
		title: asNonEmptyStr(r.title) ?? filename,
		...(description ? { description } : {}),
		artifact_status: asArtifactStatus(r.artifact_status),
		mime_type,
		byte_count,
		...(width !== undefined ? { width } : {}),
		...(height !== undefined ? { height } : {}),
		...(page_count !== undefined ? { page_count } : {}),
		uploaded_by_employee_id: asStr(r.uploaded_by_employee_id) ?? '',
		created_at: asStr(r.created_at) ?? ''
	};
}

export function decodeAttachmentMetaList(raw: unknown): AttachmentMeta[] {
	if (!Array.isArray(raw)) return [];
	const out: AttachmentMeta[] = [];
	const seen = new Set<string>();
	for (const entry of raw) {
		const meta = decodeAttachmentMeta(entry);
		if (meta && !seen.has(meta.id)) {
			seen.add(meta.id);
			out.push(meta);
		}
	}
	return out;
}
