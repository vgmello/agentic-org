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
	import type { ChecklistRemainder } from './capture-helpers';

	let {
		taskRef,
		steps,
		unconfirmedStep,
		rejectedStep,
		onedit,
		onclose,
		ondiscard
	}: ChecklistRemainder & {
		taskRef: string;
		onedit: (text: string) => void;
		onclose: () => void;
		ondiscard: () => void;
	} = $props();

	const uid = $props.id();
	const text = $derived(steps.join('\n'));
	const copyText = $derived(
		[rejectedStep?.text, ...steps].filter((step) => step?.trim()).join('\n')
	);
	let field = $state<HTMLTextAreaElement>();
	let rejectedField = $state<HTMLTextAreaElement>();
	onMount(() => (rejectedField ?? field)?.focus());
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
{#if rejectedStep}
	<div class="flex flex-col gap-2">
		<label for="{uid}-rejected" class="text-sm/6 font-medium text-fg">Rejected checklist step</label
		>
		<p id="{uid}-reason" class="text-sm/6 text-fg-muted">{rejectedStep.reason}</p>
		<textarea
			id="{uid}-rejected"
			aria-describedby="{uid}-reason"
			bind:this={rejectedField}
			class={textareaClass}
			value={rejectedStep.text}
			oninput={(event) => onedit(event.currentTarget.value)}
			rows={3}></textarea>
	</div>
{/if}
{#if steps.length}
	<div class="flex flex-col gap-2">
		<label for={uid} class="text-sm/6 font-medium text-fg">Unsaved checklist steps</label>
		<textarea id={uid} bind:this={field} class={textareaClass} value={text} rows={4} readonly
		></textarea>
	</div>
{/if}
{#if copyText}
	<p class="text-sm/6 text-fg-muted">
		Copy these steps and paste them into Add step on the Work item.
	</p>
{/if}
<DialogFooter class="flex-wrap">
	<Button type="button" variant="ghost" onclick={ondiscard}>Discard draft</Button>
	<Button type="button" variant="outline" onclick={onclose}>Close</Button>
	{#if copyText}<CopyButton text={copyText} label="Copy steps" />{/if}
	<Button href={resolve(taskHref(taskRef) as '/')}>Open {taskRef}</Button>
</DialogFooter>
