<script lang="ts">
	import { Input } from '$lib/components/ui/input';
	import { Label } from '$lib/components/ui/label';
	import { errorClass, inputClass } from '$lib/components/classes';
	import type { TaskType } from '../../types';

	let {
		uid,
		type,
		disabled,
		error,
		ref = $bindable(null),
		title = $bindable('')
	}: {
		uid: string;
		type: TaskType;
		disabled: boolean;
		error?: string;
		ref: HTMLInputElement | null;
		title: string;
	} = $props();
</script>

<div>
	<Label for="{uid}-title" class="block text-sm/6 font-medium text-fg">Title</Label>
	<Input
		id="{uid}-title"
		bind:ref
		bind:value={title}
		maxlength={120}
		{disabled}
		aria-invalid={error ? 'true' : undefined}
		aria-describedby={error ? `${uid}-title-err` : undefined}
		placeholder={type === 'bug'
			? 'Short summary of the bug'
			: type === 'request'
				? 'What do you need?'
				: 'What needs to be done?'}
		class="mt-1.5 {inputClass}"
	/>
	{#if error}
		<p id="{uid}-title-err" class={errorClass} role="alert">{error}</p>
	{/if}
</div>
