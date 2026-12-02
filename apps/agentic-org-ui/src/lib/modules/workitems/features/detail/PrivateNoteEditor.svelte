<script lang="ts">
	import type { HTMLTextareaAttributes } from 'svelte/elements';
	import { textareaClass } from '$lib/components/classes';
	import { guidePrivateNoteFilePaste } from './private-note-paste';

	let {
		value = $bindable(),
		...attributes
	}: Omit<HTMLTextareaAttributes, 'value'> & { value: string } = $props();
</script>

<textarea
	{...attributes}
	bind:value
	rows={3}
	onpaste={guidePrivateNoteFilePaste}
	class={textareaClass}></textarea>
