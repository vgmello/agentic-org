<!--
  @component
  Modal wrapper for viewing or managing an existing provider connection (`T-A803` Slice 2A).
  Mount inside `{#key}` with a fresh `ConnectionEditor`; disposes the editor on unmount and restores focus
  to the opener (or `fallback` heading when the row disappears after archiving).
-->
<script lang="ts">
	import { onDestroy } from 'svelte';
	import {
		Dialog,
		DialogContent,
		DialogDescription,
		DialogHeader,
		DialogTitle
	} from '$lib/components/ui/dialog';
	import type { ConnectionEditor } from '../../connection-editor.svelte';
	import EditConnectionForm from './EditConnectionForm.svelte';

	let {
		open = $bindable(false),
		editor,
		mayManage,
		onupdated,
		onreload,
		fallback
	}: {
		open: boolean;
		editor: ConnectionEditor;
		/** Server enforces `require_owner`; UI mirrors owner gate so plain members get read-only view. */
		mayManage: boolean;
		onupdated: () => void;
		onreload: () => void;
		fallback?: () => HTMLElement | null;
	} = $props();

	const busy = $derived(editor.busy);

	onDestroy(() => editor.dispose());

	function changeOpen(next: boolean) {
		if (!next && busy) open = true;
	}
</script>

<Dialog bind:open onOpenChange={changeOpen}>
	<DialogContent
		{fallback}
		class="max-h-[calc(100dvh-2rem)] grid-cols-[minmax(0,1fr)] overflow-y-auto max-[639px]:max-w-[calc(100%-1rem)] max-[639px]:p-4 sm:max-w-lg"
	>
		<div class="grid gap-5">
			<DialogHeader class="pr-8">
				<DialogTitle text={mayManage ? 'Manage provider connection' : 'Provider connection'} />
				<DialogDescription>
					{mayManage
						? 'Review connection details or update its settings, availability, and lifecycle.'
						: 'Read-only connection details. Only the organization owner can change provider connections.'}
				</DialogDescription>
			</DialogHeader>
			<EditConnectionForm
				{editor}
				{mayManage}
				onclose={() => (open = false)}
				{onupdated}
				{onreload}
			/>
		</div>
	</DialogContent>
</Dialog>
