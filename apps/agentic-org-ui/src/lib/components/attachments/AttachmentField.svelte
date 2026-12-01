<script lang="ts">
	import { Button } from '$lib/components/ui/button';
	import AttachmentComposer from './AttachmentComposer.svelte';
	import type { StagedAttachment } from './model';

	let {
		items = $bindable<StagedAttachment[]>([]),
		organizationId,
		disabled = false,
		maxItems,
		showVisionNote = true,
		retainPreviewsOnUnmount = false,
		beforeUpload
	}: {
		items?: StagedAttachment[];
		organizationId: string;
		disabled?: boolean;
		maxItems?: number;
		showVisionNote?: boolean;
		retainPreviewsOnUnmount?: boolean;
		beforeUpload?: (signal: AbortSignal) => Promise<void>;
	} = $props();

	let composer = $state<ReturnType<typeof AttachmentComposer>>();
	let button = $state<HTMLButtonElement | null>(null);

	export function paste(event: ClipboardEvent) {
		composer?.handlePaste(event);
	}

	export function dragover(event: DragEvent) {
		if (event.dataTransfer?.types.includes('Files')) event.preventDefault();
	}

	export function drop(event: DragEvent) {
		const files = event.dataTransfer?.files;
		if (!files?.length) return;
		event.preventDefault();
		if (!disabled) composer?.addFiles(files);
	}

	export function clear() {
		composer?.clear();
	}
</script>

<div>
	<Button
		bind:ref={button}
		type="button"
		size="sm"
		variant="outline"
		{disabled}
		onclick={() => composer?.openPicker()}
	>
		{maxItems === 1 ? 'Choose file' : 'Attach files'}
	</Button>
	<AttachmentComposer
		bind:this={composer}
		bind:items
		{organizationId}
		{disabled}
		{maxItems}
		{showVisionNote}
		{retainPreviewsOnUnmount}
		{beforeUpload}
		onItemsChange={(next) => (items = next)}
		attachButton={button ?? undefined}
	/>
</div>
