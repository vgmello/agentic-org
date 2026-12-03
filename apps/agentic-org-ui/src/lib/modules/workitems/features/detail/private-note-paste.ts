import { toast } from 'svelte-sonner';
import { extractClipboardFiles } from '$lib/components/attachments/model';

export function guidePrivateNoteFilePaste(event: ClipboardEvent): void {
	if (!extractClipboardFiles(event).length) return;
	if (!event.clipboardData?.types.includes('text/plain')) event.preventDefault();
	toast.info(
		'Private notes contain text only. Use My Private Files to keep an attachment private.'
	);
}
