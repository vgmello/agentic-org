<script lang="ts">
	import { ANNOUNCEMENT_REASONS, REASON_LABEL, type AnnouncementReason } from '../../types';

	let {
		value = $bindable(),
		disabled = false,
		invalid = false,
		onchange
	}: {
		value: AnnouncementReason | '' | undefined;
		disabled?: boolean;
		invalid?: boolean;
		onchange?: () => void;
	} = $props();

	const hintId = $props.id();
</script>

<div class="mt-2 flex flex-wrap items-center gap-x-3 gap-y-2 text-xs/5 text-fg-muted">
	<label class="inline-flex items-center gap-x-1">
		<input
			type="checkbox"
			checked={value !== undefined}
			{disabled}
			aria-describedby={value !== undefined ? hintId : undefined}
			onchange={(event) => {
				value = event.currentTarget.checked ? '' : undefined;
				onchange?.();
			}}
			class="accent-primary"
		/>
		Announcement
	</label>
	{#if value !== undefined}
		<label class="inline-flex items-center gap-x-2">
			Reason
			<select
				bind:value
				required
				{disabled}
				aria-invalid={invalid ? true : undefined}
				aria-describedby={hintId}
				onchange={() => onchange?.()}
				class="min-h-9 rounded-md border border-field-border bg-surface px-2 text-fg focus-visible:outline-2 focus-visible:outline-focus"
			>
				<option value="" disabled>Select a reason</option>
				{#each ANNOUNCEMENT_REASONS as reason (reason)}
					<option value={reason}>{REASON_LABEL[reason]}</option>
				{/each}
			</select>
		</label>
		<p id={hintId} class="basis-full">
			Delivers passively to channel members' inboxes without waking idle agents unless @mentioned.
		</p>
	{/if}
</div>
