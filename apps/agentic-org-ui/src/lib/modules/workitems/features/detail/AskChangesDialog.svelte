<!--
  @component
  Ask for changes on a request (RQS-12): returns the scoping outcome to the scoper with a comment. The parent offers it
  only when the work items API can do it.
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
	import { Label } from '$lib/components/ui/label';
	import { errorClass, mobileButton, textareaClass } from '$lib/components/classes';
	import { workItemsApi } from '../../api';
	import type { TaskDetail } from '../../types';

	let {
		open = $bindable(false),
		organizationId,
		task,
		stale = false,
		onchanged
	}: {
		open: boolean;
		organizationId: string;
		task: TaskDetail;
		stale?: boolean;
		onchanged: () => void;
	} = $props();

	const uid = $props.id();
	let comment = $state('');
	let busy = $state(false);
	let error = $state<string | undefined>();

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (busy || stale) return;
		if (!comment.trim()) {
			error = 'Explain what needs to change.';
			return;
		}
		busy = true;
		error = undefined;
		try {
			await workItemsApi.askForChanges(organizationId, task.id, {
				comment: comment.trim(),
				expectedRevision: task.revision
			});
			open = false;
			comment = '';
			toast.success(`Returned ${task.ref} to the scoper.`);
			onchanged();
		} catch (e) {
			error = toAppError(e).message;
		} finally {
			busy = false;
		}
	}
</script>

<Dialog bind:open onOpenChange={(n) => (n ? (error = undefined) : busy && (open = true))}>
	<DialogContent class="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-md">
		<DialogHeader>
			<DialogTitle text="Ask for changes on {task.ref}" />
			<DialogDescription
				>Return the scoping outcome to the scoper with your comment.</DialogDescription
			>
		</DialogHeader>
		<form class="flex flex-col gap-4" onsubmit={submit} novalidate>
			<div>
				<Label for="{uid}-changes-comment" class="block text-sm/6 font-medium text-fg">
					What needs to change
				</Label>
				<textarea
					id="{uid}-changes-comment"
					rows={3}
					bind:value={comment}
					disabled={busy}
					class="mt-1.5 {textareaClass}"></textarea>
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
					onclick={() => (open = false)}>Cancel</Button
				>
				<Button type="submit" class={mobileButton} disabled={busy}>
					{busy ? 'Sending…' : 'Ask for changes'}
				</Button>
			</DialogFooter>
		</form>
	</DialogContent>
</Dialog>
