<!--
  @component
  Merge a request into another open request (RQS-12): closes it as Cancelled and links it to the target. The parent
  offers it only when the work items API can do it.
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
	import { errorClass, inputClass, mobileButton } from '$lib/components/classes';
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
	let ref = $state('');
	let busy = $state(false);
	let error = $state<string | undefined>();

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (busy || stale) return;
		const target = ref.trim().toUpperCase();
		if (!target) {
			error = 'Enter the target request reference (for example T-A43).';
			return;
		}
		busy = true;
		error = undefined;
		try {
			await workItemsApi.merge(organizationId, task.id, {
				intoRef: target,
				expectedRevision: task.revision
			});
			open = false;
			ref = '';
			toast.success(`Merged ${task.ref} into ${target}.`);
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
			<DialogTitle text="Merge {task.ref} into another request" />
			<DialogDescription>
				Closes {task.ref} as Cancelled and links it to the chosen open request.
			</DialogDescription>
		</DialogHeader>
		<form class="flex flex-col gap-4" onsubmit={submit} novalidate>
			<div>
				<Label for="{uid}-merge-ref" class="block text-sm/6 font-medium text-fg">
					Target request reference
				</Label>
				<Input
					id="{uid}-merge-ref"
					bind:value={ref}
					placeholder="T-B17"
					disabled={busy}
					class="mt-1.5 {inputClass}"
				/>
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
					{busy ? 'Merging…' : 'Merge request'}
				</Button>
			</DialogFooter>
		</form>
	</DialogContent>
</Dialog>
