<!--
  @component
  Labels row of the task Details list (TASK-371): chips shown as-is (`model:<id>` and `effort:<tier>`
  route agent turns), each removable by keyboard, plus an add field. Every change is one `setLabels`
  call that replaces the whole set at the task's revision.
-->
<script lang="ts">
	import { tick } from 'svelte';
	import X from '@lucide/svelte/icons/x';
	import { toast } from 'svelte-sonner';
	import { toAppError } from '$lib/proto';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { ModalTooltip } from '$lib/components/ui/tooltip';
	import { errorClass } from '$lib/components/classes';
	import { workItemsApi } from '../../api';
	import { labelsDescribedBy, parseLabels } from '../../present';
	import type { TaskDetail } from '../../types';

	let {
		organizationId,
		task,
		editable,
		onchanged
	}: {
		organizationId: string;
		task: TaskDetail;
		editable: boolean;
		onchanged: () => void;
	} = $props();

	const uid = $props.id();
	// The saved set shows until the reloaded task (a newer revision) replaces it.
	let saved = $state.raw<{ revision: number; labels: string[] } | null>(null);
	const labels = $derived(saved?.revision === task.revision ? saved.labels : task.labels);
	let text = $state('');
	let busy = $state(false);
	let error = $state<string | undefined>();
	// Until the reload lands, the next change has no known revision to send.
	const pending = $derived(busy || saved?.revision === task.revision);
	let list = $state<HTMLUListElement | null>(null);
	let input = $state<HTMLInputElement | null>(null);

	const REFUSAL: Record<string, string> = {
		invalid_request:
			'Labels use lowercase letters and digits, with . _ : / - inside, up to 64 characters. Use at most one model:<id> label with a valid model ID, and one effort: label (low, medium, high, xhigh or max).',
		too_large: 'A task can have at most 64 labels.',
		conflict: 'This task changed. Reload to see its latest labels.'
	};

	async function save(next: string[]): Promise<boolean> {
		if (pending) return false;
		busy = true;
		error = undefined;
		try {
			await workItemsApi.setLabels(organizationId, task.id, {
				labels: next,
				expectedRevision: task.revision
			});
			saved = { revision: task.revision, labels: next };
			toast.success(`Labels updated on ${task.ref}.`);
			onchanged();
			return true;
		} catch (e) {
			const failure = toAppError(e);
			error = REFUSAL[failure.code] ?? "Couldn't save labels. Try again.";
			return false;
		} finally {
			busy = false;
		}
	}

	async function add(event: SubmitEvent) {
		event.preventDefault();
		const next = [...new Set([...labels, ...parseLabels(text)])];
		if (next.length === labels.length) return;
		if (await save(next)) text = '';
	}

	async function remove(index: number) {
		if (!(await save(labels.filter((_, i) => i !== index)))) return;
		await tick();
		// Focus the chip that took this one's place, else the previous one, else the add field.
		const buttons = list?.querySelectorAll('button') ?? [];
		(buttons[Math.min(index, buttons.length - 1)] ?? input)?.focus();
	}
</script>

<div class="flex items-baseline justify-between gap-3 py-2" data-testid="task-labels">
	<dt class="text-xs/5 text-fg-muted">Labels</dt>
	<dd class="flex min-w-0 flex-col items-end gap-1.5">
		{#if labels.length > 0}
			<ul bind:this={list} aria-label="Labels" class="flex flex-wrap justify-end gap-1">
				{#each labels as label, i (label)}
					<li
						class="inline-flex max-w-full items-center gap-1 rounded bg-surface-overlay px-2 py-0.5 font-mono text-xs/5 text-fg-body"
					>
						<span class="min-w-0 [overflow-wrap:anywhere]">{label}</span>
						{#if editable}
							<ModalTooltip label="Remove label {label}">
								<button
									type="button"
									class="inline-flex items-center justify-center rounded text-fg-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus [@media(pointer:coarse)]:min-h-11 [@media(pointer:coarse)]:min-w-11"
									aria-label="Remove label {label}"
									aria-disabled={pending}
									onclick={() => void remove(i)}
								>
									<X class="size-3" aria-hidden="true" />
								</button>
							</ModalTooltip>
						{/if}
					</li>
				{/each}
			</ul>
		{:else}
			<span class="text-fg-muted">No labels</span>
		{/if}
		{#if editable}
			<form class="flex items-center gap-1.5" onsubmit={add}>
				<Input
					bind:ref={input}
					bind:value={text}
					aria-label="Add labels"
					aria-describedby={labelsDescribedBy(uid, error)}
					aria-invalid={error ? 'true' : undefined}
					placeholder="backend, effort:high"
					class="h-8 w-40 text-xs"
				/>
				<Button type="submit" variant="outline" size="sm" aria-disabled={pending}>
					{pending ? 'Saving…' : 'Add'}
				</Button>
			</form>
			<p id="{uid}-labels-hint" class="text-xs/5 text-fg-muted">Separate with commas.</p>
			{#if error}
				<p id="{uid}-labels-error" class={errorClass} role="alert">{error}</p>
			{/if}
		{/if}
	</dd>
</div>
