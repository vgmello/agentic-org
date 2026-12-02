<script lang="ts">
	import { TYPE_WORD } from '../../present';
	import type { TaskType } from '../../types';

	let {
		uid,
		type,
		disabled,
		onselect
	}: {
		uid: string;
		type: TaskType;
		disabled: boolean;
		onselect: (value: TaskType) => void;
	} = $props();
</script>

<fieldset class="flex flex-col gap-1.5">
	<legend class="text-sm/6 font-medium text-fg">Type</legend>
	<div class="flex flex-wrap gap-2" role="radiogroup" aria-label="Work item type">
		{#each ['task', 'bug', 'request'] as const as itemType (itemType)}
			<label
				class="inline-flex cursor-pointer items-center gap-2 rounded-md px-3 py-1.5 text-sm/6 ring-1 ring-inset max-[639px]:min-h-11 {type ===
				itemType
					? 'bg-primary/10 font-semibold text-brand-text ring-brand/40'
					: 'bg-surface-raised text-fg-secondary ring-line hover:bg-surface-overlay'}"
			>
				<input
					type="radio"
					name="{uid}-type"
					value={itemType}
					checked={type === itemType}
					onchange={() => onselect(itemType)}
					{disabled}
					class="sr-only"
				/>
				{TYPE_WORD[itemType]}
			</label>
		{/each}
	</div>
</fieldset>
