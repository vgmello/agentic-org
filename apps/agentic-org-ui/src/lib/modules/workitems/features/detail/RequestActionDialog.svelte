<!--
  @component
  Ask for changes on a request, or merge it into another open request (RQS-12). The parent mounts it only while open,
  so each opening starts clean, and loads it only when the work items API can do the action.
-->
<script lang="ts">
	import { toast } from 'svelte-sonner';
	import { toAppError } from '$lib/proto';
	import { Button } from '$lib/components/ui/button';
	import {
		Dialog,
		DialogContent,
		DialogDescription,
		DialogFooter,
		DialogHeader,
		DialogTitle
	} from '$lib/components/ui/dialog';
	import { Input } from '$lib/components/ui/input';
	import { Label } from '$lib/components/ui/label';
	import { errorClass, inputClass, mobileButton, textareaClass } from '$lib/components/classes';
	import { workItemsApi } from '../../api';
	import type { TaskDetail } from '../../types';

	let {
		kind,
		organizationId,
		task,
		stale = false,
		onchanged,
		onclose
	}: {
		kind: 'changes' | 'merge';
		organizationId: string;
		task: TaskDetail;
		stale?: boolean;
		onchanged: () => void;
		onclose: () => void;
	} = $props();

	const uid = $props.id();
	const merge = $derived(kind === 'merge');
	let open = $state(true);
	let value = $state('');
	let busy = $state(false);
	let error = $state<string | undefined>();

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (busy || stale) return;
		const text = merge ? value.trim().toUpperCase() : value.trim();
		if (!text) {
			error = merge
				? 'Enter the target request reference (for example T-A43).'
				: 'Explain what needs to change.';
			return;
		}
		busy = true;
		error = undefined;
		try {
			const expectedRevision = task.revision;
			if (merge) {
				await workItemsApi.merge(organizationId, task.id, { intoRef: text, expectedRevision });
				toast.success(`Merged ${task.ref} into ${text}.`);
			} else {
				await workItemsApi.askForChanges(organizationId, task.id, {
					comment: text,
					expectedRevision
				});
				toast.success(`Returned ${task.ref} to the scoper.`);
			}
			onclose();
			onchanged();
		} catch (e) {
			error = toAppError(e).message;
		} finally {
			busy = false;
		}
	}
</script>

<!-- Close requests while busy are ignored; any other close unmounts the dialog through the parent. -->
<Dialog bind:open onOpenChange={(n) => (n || busy ? (open = true) : onclose())}>
	<DialogContent class="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-md">
		<DialogHeader>
			<DialogTitle
				text={merge ? `Merge ${task.ref} into another request` : `Ask for changes on ${task.ref}`}
			/>
			<DialogDescription>
				{merge
					? `Closes ${task.ref} as Cancelled and links it to the chosen open request.`
					: 'Return the scoping outcome to the scoper with your comment.'}
			</DialogDescription>
		</DialogHeader>
		<form class="flex flex-col gap-4" onsubmit={submit} novalidate>
			<div>
				<Label for="{uid}-value" class="block text-sm/6 font-medium text-fg">
					{merge ? 'Target request reference' : 'What needs to change'}
				</Label>
				{#if merge}
					<Input
						id="{uid}-value"
						bind:value
						placeholder="T-B17"
						disabled={busy}
						class="mt-1.5 {inputClass}"
					/>
				{:else}
					<textarea
						id="{uid}-value"
						rows={3}
						bind:value
						disabled={busy}
						class="mt-1.5 {textareaClass}"></textarea>
				{/if}
				{#if error}
					<p class={errorClass} role="alert">{error}</p>
				{/if}
			</div>
			<DialogFooter>
				<Button
					type="button"
					variant="outline"
					class={mobileButton}
					disabled={busy}
					onclick={onclose}>Cancel</Button
				>
				<Button type="submit" class={mobileButton} disabled={busy}>
					{#if merge}{busy ? 'Merging…' : 'Merge request'}{:else}{busy
							? 'Sending…'
							: 'Ask for changes'}{/if}
				</Button>
			</DialogFooter>
		</form>
	</DialogContent>
</Dialog>
