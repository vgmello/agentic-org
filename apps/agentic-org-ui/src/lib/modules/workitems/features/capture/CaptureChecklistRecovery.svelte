<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import CopyButton from '$lib/components/CopyButton.svelte';
	import { textareaClass } from '$lib/components/classes';
	import { Button } from '$lib/components/ui/button';
	import {
		DialogDescription,
		DialogFooter,
		DialogHeader,
		DialogTitle
	} from '$lib/components/ui/dialog';
	import { taskHref } from '../../present';

	let {
		taskRef,
		steps,
		unconfirmedStep,
		onclose,
		ondiscard
	}: {
		taskRef: string;
		steps: string[];
		unconfirmedStep?: string;
		onclose: () => void;
		ondiscard: () => void;
	} = $props();

	const uid = $props.id();
	const text = $derived(steps.join('\n'));
	let field = $state<HTMLTextAreaElement>();
	onMount(() => field?.focus());
</script>

<DialogHeader>
	<DialogTitle text="Checklist for {taskRef}" />
	<DialogDescription>
		<span role="status">{taskRef} was created. Review the remaining checklist steps.</span>
	</DialogDescription>
</DialogHeader>
{#if unconfirmedStep}
	<div class="flex flex-col gap-2">
		<p class="text-sm/6 font-medium text-fg">Unconfirmed checklist step</p>
		<p class="whitespace-pre-wrap text-sm/6 text-fg">{unconfirmedStep}</p>
		<p class="text-sm/6 text-fg-muted">
			Check the saved checklist before adding this step. It may already be there.
		</p>
	</div>
{/if}
{#if steps.length}
	<div class="flex flex-col gap-2">
		<label for={uid} class="text-sm/6 font-medium text-fg">Unsaved checklist steps</label>
		<textarea id={uid} bind:this={field} class={textareaClass} value={text} rows={4} readonly
		></textarea>
		<p class="text-sm/6 text-fg-muted">
			Copy these steps and paste them into Add step on the Work item.
		</p>
	</div>
{/if}
<DialogFooter class="flex-wrap">
	<Button type="button" variant="ghost" onclick={ondiscard}>Discard draft</Button>
	<Button type="button" variant="outline" onclick={onclose}>Close</Button>
	{#if steps.length}<CopyButton {text} label="Copy steps" />{/if}
	<Button href={resolve(taskHref(taskRef) as '/')}>Open {taskRef}</Button>
</DialogFooter>
