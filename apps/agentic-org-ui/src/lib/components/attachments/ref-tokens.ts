// Inline attachment reference tokens (`[Image 1]` / `[File 1]`): numbering per kind in tray order,
// caret insertion, single-pass renumbering on removal, atomic Backspace deletion, and sent-message lookup.
import type { AttachmentMeta } from '$lib/platform/http/attachments';
import { isRasterImage } from './model';

const TOKEN_RE = /\[(Image|File) ([1-9]\d{0,3})\]/g;
const SPACED_TOKEN_RE = /( ?)\[(Image|File) ([1-9]\d{0,3})\]( ?)/g;
const TOKEN_BEFORE_CARET = /\[(Image|File) ([1-9]\d{0,3})\]$/;

export type AttachmentRefKind = 'Image' | 'File';

export interface LabelledRefId {
	readonly id: string;
	readonly label: string;
}

export interface AttachmentRefTarget {
	readonly attachment: AttachmentMeta;
	readonly kind: 'image' | 'file';
	/** Index inside the raster-images slice (for ImageLightbox), or -1 for non-image files. */
	readonly imageIndex: number;
	readonly label: string;
}

export function attachmentKindLabel(mimeType: string): AttachmentRefKind {
	return isRasterImage(mimeType) ? 'Image' : 'File';
}

export function attachmentRefToken(label: string): string {
	return `[${label}]`;
}

/** Number each attachment per kind in tray order: Image 1, Image 2, File 1. */
export function attachmentRefLabels(items: readonly { mimeType: string }[]): string[] {
	const counts: Record<AttachmentRefKind, number> = { Image: 0, File: 0 };
	return items.map((item) => {
		const kind = attachmentKindLabel(item.mimeType);
		counts[kind] += 1;
		return `${kind} ${counts[kind]}`;
	});
}

export function attachmentMetaRefLabels(items: readonly AttachmentMeta[]): string[] {
	const counts: Record<AttachmentRefKind, number> = { Image: 0, File: 0 };
	return items.map((item) => {
		const kind = attachmentKindLabel(item.mime_type);
		counts[kind] += 1;
		return `${kind} ${counts[kind]}`;
	});
}

export function labelledAttachmentIds(
	items: readonly { localId: string; mimeType: string }[]
): LabelledRefId[] {
	const labels = attachmentRefLabels(items);
	return items.map((item, i) => ({ id: item.localId, label: labels[i] }));
}

export function attachmentLabelsInText(text: string): Set<string> {
	const found = new Set<string>();
	for (const match of text.matchAll(TOKEN_RE)) {
		found.add(`${match[1]} ${match[2]}`);
	}
	return found;
}

export function hasMatchingAttachmentRef(
	text: string,
	attachments: readonly AttachmentMeta[] | undefined
): boolean {
	if (!attachments?.length) return false;
	const used = attachmentLabelsInText(text);
	if (!used.size) return false;
	return attachmentMetaRefLabels(attachments).some((label) => used.has(label));
}

export function buildAttachmentRefLookup(
	attachments: readonly AttachmentMeta[] | undefined
): Map<string, AttachmentRefTarget> {
	const lookup = new Map<string, AttachmentRefTarget>();
	if (!attachments?.length) return lookup;
	let imageCount = 0;
	let fileCount = 0;
	for (const attachment of attachments) {
		if (isRasterImage(attachment.mime_type)) {
			const imageIndex = imageCount;
			imageCount += 1;
			const label = `Image ${imageCount}`;
			lookup.set(label, { attachment, kind: 'image', imageIndex, label });
		} else {
			fileCount += 1;
			const label = `File ${fileCount}`;
			lookup.set(label, { attachment, kind: 'file', imageIndex: -1, label });
		}
	}
	return lookup;
}

/** Map old label -> new label, or "" when that attachment was removed. */
export function relabelAttachmentMap(
	before: readonly LabelledRefId[],
	after: readonly LabelledRefId[]
): Map<string, string> {
	const now = new Map(after.map((item) => [item.id, item.label]));
	return new Map(before.map((item) => [item.label, now.get(item.id) ?? '']));
}

/**
 * Single-pass renumber/remove so `Image 2 -> Image 1` never chains.
 * Hand-typed tokens not present in `map` are preserved as written.
 */
export function renumberAttachmentRefTokens(
	text: string,
	map: ReadonlyMap<string, string>
): string {
	if (!map.size) return text;
	return text.replace(
		SPACED_TOKEN_RE,
		(all, lead: string, kind: string, num: string, trail: string) => {
			const to = map.get(`${kind} ${num}`);
			if (to === undefined) return all;
			if (!to) return lead && trail ? ' ' : '';
			return `${lead}${attachmentRefToken(to)}${trail}`;
		}
	);
}

/** Insert space-padded `[Image 1]` / `[File 1]` tokens at `[start, end]`. */
export function insertAttachmentRefTokens(
	text: string,
	start: number,
	end: number,
	labels: readonly string[]
): { text: string; caret: number } {
	if (!labels.length) return { text, caret: end };
	const safeStart = Math.max(0, Math.min(start, text.length));
	const safeEnd = Math.max(safeStart, Math.min(end, text.length));
	const lead = safeStart > 0 && !/\s$/.test(text.slice(0, safeStart)) ? ' ' : '';
	const trail = /^\s/.test(text.slice(safeEnd)) ? '' : ' ';
	const inserted = `${lead}${labels.map(attachmentRefToken).join(' ')}${trail}`;
	return {
		text: text.slice(0, safeStart) + inserted + text.slice(safeEnd),
		caret: safeStart + inserted.length
	};
}

/**
 * Atomic Backspace immediately after an active `[Image N]` / `[File N]` token.
 * Leaves the attachment staged in the tray; returns `undefined` when not after an active token.
 */
export function deleteAttachmentRefTokenBeforeCaret(
	text: string,
	start: number,
	end: number,
	activeLabels: readonly string[]
): { text: string; caret: number; deletedLabel: string } | undefined {
	if (start !== end || start <= 0 || !activeLabels.length) return undefined;
	const match = TOKEN_BEFORE_CARET.exec(text.slice(0, start));
	if (!match) return undefined;
	const label = `${match[1]} ${match[2]}`;
	if (!activeLabels.includes(label)) return undefined;
	const nextCaret = start - match[0].length;
	return {
		text: text.slice(0, nextCaret) + text.slice(start),
		caret: nextCaret,
		deletedLabel: label
	};
}
